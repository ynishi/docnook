//! What the tests of the server share: a router over two spaces of memory, tokens of
//! throwaway values, and a way to send a request in-process and read the answer.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use bytes::Bytes;
use docnook_core::domain::DocumentId;
use docnook_core::infra::MemoryLocation;
use docnook_server::budget::Budget;
use docnook_server::http::{self, AppState};
use docnook_server::places::{AnyLocation, Space, SpaceLibrary};
use docnook_server::tokens::{TokenTable, Tokens, digest_of};
use http_body_util::BodyExt;
use tower::ServiceExt;

/// A token of the space `alpha` that may delete, as `alice`.
pub const ALICE: &str = "alice-token-0000000000000000000000000000000";
/// A token of the space `alpha` that may not delete, as `reader`.
pub const READER: &str = "reader-token-000000000000000000000000000000";
/// A token of the space `beta` that may delete, as `bob`.
pub const BOB: &str = "bob-token-00000000000000000000000000000000000";

/// How the router under test is made.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub budget_bytes: u64,
    pub budget_wait: Duration,
    pub body_limit: u64,
    pub request_timeout: Duration,
    pub verify_timeout: Duration,
    pub send_timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            budget_bytes: 64 * 1024 * 1024,
            budget_wait: Duration::from_millis(100),
            body_limit: 8 * 1024 * 1024,
            request_timeout: Duration::from_secs(30),
            verify_timeout: Duration::from_secs(30),
            send_timeout: Duration::from_secs(30),
        }
    }
}

/// The text of a token table: a row is the token, the space, the actor and `delete`.
pub fn table_text(rows: &[(&str, &str, &str, &str)]) -> String {
    rows.iter()
        .map(|(token, space, actor, delete)| {
            format!(
                "[[token]]\ndigest = \"{}\"\nspace = \"{space}\"\nactor = \"{actor}\"\ndelete = \"{delete}\"\n",
                digest_of(token.as_bytes())
            )
        })
        .collect()
}

/// The tokens of the three holders above.
pub fn rows() -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    vec![
        (ALICE, "alpha", "alice", "allowed"),
        (READER, "alpha", "reader", "denied"),
        (BOB, "beta", "bob", "allowed"),
    ]
}

/// The library of a space of memory, whose reads are counted against `budget`.
pub fn space(name: &str, location: MemoryLocation, budget: &Arc<Budget>) -> SpaceLibrary {
    SpaceLibrary::over(
        Space::new(name).expect("a valid space"),
        AnyLocation::Memory(location),
        Arc::clone(budget),
    )
}

/// A router over the given libraries and rows of a token table.
pub fn router_over(
    options: Options,
    budget: &Arc<Budget>,
    libraries: Vec<SpaceLibrary>,
    rows: &[(&str, &str, &str, &str)],
) -> Router {
    let table = TokenTable::parse(&table_text(rows)).expect("a valid table");
    let tokens = Tokens::build(table, libraries).expect("every space has a place");
    http::router(
        AppState::new(
            tokens,
            Arc::clone(budget),
            options.body_limit,
            options.send_timeout,
        ),
        options.request_timeout,
        options.verify_timeout,
    )
}

/// A router over two empty spaces of memory, `alpha` and `beta`, and the three tokens.
pub fn plain(options: Options) -> (Router, Arc<Budget>) {
    let budget = Arc::new(Budget::new(options.budget_bytes, options.budget_wait));
    let libraries = vec![
        space("alpha", MemoryLocation::new(), &budget),
        space("beta", MemoryLocation::new(), &budget),
    ];
    let router = router_over(options, &budget, libraries, &rows());
    (router, budget)
}

/// What came back.
#[derive(Debug)]
pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Answer {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("not JSON ({error}): {:?}", self.body))
    }

    pub fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or_default().to_owned()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }
}

/// A request with a bearer token and a body.
pub fn request(method: Method, uri: &str, token: Option<&str>, body: Vec<u8>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::from(body)).expect("a request")
}

/// Sends a request in-process and reads the whole answer, which returns the memory
/// the body counted.
pub async fn send(router: &Router, request: Request<Body>) -> Answer {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("a router answers");
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("a body").to_bytes();
    Answer {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

/// Sends a request and gives back the answer without reading the body, so that what
/// the body counts is still held.
pub async fn send_unread(
    router: &Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::Response<Body>) {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("a router answers");
    (response.status(), response)
}

/// The id of some bytes, as text.
pub fn id_of(bytes: &[u8]) -> String {
    DocumentId::digest(bytes).to_string()
}

/// `POST /v1/documents/{id}` for `bytes`, with `extra` after the size.
pub fn add_request(token: &str, bytes: &[u8], extra: &str) -> Request<Body> {
    request(
        Method::POST,
        &format!(
            "/v1/documents/{}?size={}&media_type=text/plain{extra}",
            id_of(bytes),
            bytes.len()
        ),
        Some(token),
        bytes.to_vec(),
    )
}

/// `GET` of a path with a token.
pub fn get_request(token: &str, path: &str) -> Request<Body> {
    request(Method::GET, path, Some(token), Vec::new())
}

/// Adds `bytes` as `token` and expects it to be accepted.
pub async fn add(router: &Router, token: &str, bytes: &[u8]) -> Answer {
    let answer = send(router, add_request(token, bytes, "")).await;
    assert!(
        answer.status == StatusCode::CREATED || answer.status == StatusCode::OK,
        "{answer:?}"
    );
    answer
}
