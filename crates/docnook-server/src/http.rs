//! The HTTP surface: the router, what each handler reads from a request, and the
//! use case it calls. It decides nothing that another module decides: who the
//! caller is ([`crate::tokens`]), which status a result is ([`crate::status`]), how
//! much memory is held ([`crate::budget`]), what the JSON looks like
//! ([`docnook_core::api`]), and what a query string means ([`query`]).
//!
//! ```text
//! request ──> log ──> deadline (request, or verify) ──> route
//!                                                          │
//!   extractors, in this order:  Authed (the token --> Grant, else 401)
//!                               DocId  (the path, else 400)
//!                               query / JSON body / body    (else 400, 413, 422)
//!                                                          │
//!   handler: calls one method of the Grant ──> Outcome ──> status::respond ──> Reply
//! ```
//!
//! The token is checked before anything of the request is read, so a request that is
//! not authenticated costs the server nothing but the answer. A handler calls only
//! the methods of [`Grant`] and of the
//! [`DeleteGrant`](crate::tokens::DeleteGrant) that [`Grant::may_delete`] gives, and
//! this module may not name `Library` or `SpaceLibrary`, a status code or a response
//! type (`arch-lint.toml`), so that it cannot do anything else.
//!
//! # The surface
//!
//! The paths, the methods, what each needs and what it answers are the table in the
//! crate doc ([`crate`], "The HTTP surface"), and the status of every answer is the
//! table in [`crate::status`]; they are not written again here. The query strings are
//! in [`query`]; the bodies and the answers are the shapes of [`docnook_core::api`].
//!
//! - **An add is a `POST`, not a `PUT`.** Sending it again writes another origin
//!   entry (rule 1 of `docnook::model`), so it is not idempotent. A client that
//!   retries an add after a timeout adds an origin each time it does.
//! - **An unlink of a link that is not there still writes an entry.** `Library`
//!   writes the `LinkRemoved` entry whenever the document is stored, and the set of
//!   links does not change.
//! - **A body is read up to its `size`.** The `size` is a claim and is not believed
//!   (see [`Upload`]): the handler reads no more than
//!   that, and stops at the first byte past it. A `size` over the body limit, or
//!   whose double does not fit the memory budget, is refused before the body is read.
//!
//! # Logs
//!
//! One line a request: the method, the matched route (`/v1/documents/{id}`, never
//! the path as it came), the status, how long it took and the space of the token. The
//! query, the `Authorization` header and the body are never written.
//!
//! # Shutdown
//!
//! [`serve`] stops taking connections when the signal comes, waits for the requests
//! that are running for as long as the grace says, and then drops what is left. A
//! request that is dropped is a stop midway in the sense of the contract of the
//! place (G3): the next add or remove of that document finishes it.

pub mod query;

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{FromRequest, FromRequestParts, MatchedPath, Path, RawQuery, Request, State};
use axum::http::header;
use axum::http::request::Parts;
use axum::middleware::{self, Next};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::serve::Listener;
use bytes::{Bytes, BytesMut};
use docnook_core::api::{LinkRequestDto, VerifyRequestDto, parse};
use docnook_core::app::Upload;
use docnook_core::domain::DocumentId;
use http_body_util::BodyExt;
use serde::de::DeserializeOwned;
use tokio::sync::Notify;

use crate::budget::Budget;
use crate::send::Stalls;
use crate::status::{self, Invalid, Outcome, Reply};
use crate::tokens::{Grant, Tokens};

/// The most bytes a JSON body of a request may have. A link and a verify request are
/// a few hundred bytes at most; the bytes of a document are not sent this way.
const JSON_LIMIT: usize = 64 * 1024;

/// What the handlers share.
#[derive(Clone, Debug)]
pub struct AppState {
    tokens: Arc<Tokens>,
    budget: Arc<Budget>,
    body_limit: u64,
    send_timeout: Duration,
}

impl AppState {
    /// The state of a server that knows `tokens`, holds at most what `budget`
    /// allows, takes the bytes of a document up to `body_limit` bytes, and gives
    /// the body of a get `send_timeout` to be sent in.
    #[must_use]
    pub fn new(
        tokens: Tokens,
        budget: Arc<Budget>,
        body_limit: u64,
        send_timeout: Duration,
    ) -> Self {
        Self {
            tokens: Arc::new(tokens),
            budget,
            body_limit,
            send_timeout,
        }
    }
}

/// The space of the request, written by the extractor that read the token and read
/// by the log when the request is over.
#[derive(Clone, Debug, Default)]
struct SpaceSlot(Arc<Mutex<Option<String>>>);

impl SpaceSlot {
    fn set(&self, name: &str) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.to_owned());
    }

    fn get(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The caller: the grant the `Authorization` header stands for.
struct Authed(Grant);

impl FromRequestParts<AppState> for Authed {
    type Rejection = Reply;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Reply> {
        let header = parts
            .headers
            .get(header::AUTHORIZATION)
            .map(|value| value.as_bytes());
        match state.tokens.grant(header) {
            Ok(grant) => {
                if let Some(slot) = parts.extensions.get::<SpaceSlot>() {
                    slot.set(grant.space().as_str());
                }
                Ok(Self(grant))
            }
            Err(refused) => {
                // Which way the request was refused is for the log, not for the client.
                tracing::info!(reason = %refused, "the request is not authenticated");
                Err(status::respond(Outcome::Refused(refused)))
            }
        }
    }
}

fn invalid(message: impl Into<String>) -> Reply {
    status::respond(Outcome::Invalid(Invalid::new(message)))
}

/// The document of the path.
struct DocId(DocumentId);

impl FromRequestParts<AppState> for DocId {
    type Rejection = Reply;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Reply> {
        let Path(text) = Path::<String>::from_request_parts(parts, state)
            .await
            .map_err(|_| invalid("the path has no document id"))?;
        parse::document_id(&text)
            .map(Self)
            .map_err(|why| invalid(format!("the document id is not valid: {why}")))
    }
}

/// A JSON body of a request, read up to [`JSON_LIMIT`].
struct JsonBody<T>(T);

impl<T: DeserializeOwned> FromRequest<AppState> for JsonBody<T> {
    type Rejection = Reply;

    async fn from_request(request: Request, _state: &AppState) -> Result<Self, Reply> {
        let bytes = axum::body::to_bytes(request.into_body(), JSON_LIMIT)
            .await
            .map_err(|_| {
                invalid(
                    "the body could not be read within the size a request of this kind may have",
                )
            })?;
        serde_json::from_slice(&bytes).map(Self).map_err(|error| {
            invalid(format!(
                "the body is not the JSON this path takes (line {}, column {})",
                error.line(),
                error.column()
            ))
        })
    }
}

/// The reason a body could not be read as a document.
enum BodyError {
    /// More bytes than `size` came.
    Longer,
    /// The connection failed while the body was read.
    Unreadable,
}

/// Reads the body, which must not be longer than `size`. The buffer is made once, for
/// `size` bytes, and no more is held than the permit of the add counts.
async fn read_body(mut body: Body, size: usize) -> Result<Bytes, BodyError> {
    let mut data = BytesMut::with_capacity(size);
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| BodyError::Unreadable)?;
        match frame.into_data() {
            Ok(chunk) => {
                if chunk.len() > size - data.len() {
                    return Err(BodyError::Longer);
                }
                data.extend_from_slice(&chunk);
            }
            // Trailers carry no bytes of the document.
            Err(_trailers) => {}
        }
    }
    Ok(data.freeze())
}

async fn healthz() -> Reply {
    status::respond(Outcome::Healthy)
}

async fn add(
    State(state): State<AppState>,
    Authed(grant): Authed,
    DocId(id): DocId,
    RawQuery(raw): RawQuery,
    headers: axum::http::HeaderMap,
    body: Body,
) -> Reply {
    // A header that is there and is not text is wrong; it is not an absent one.
    let content_type = match headers
        .get(header::CONTENT_TYPE)
        .map(|value| value.to_str())
    {
        None => None,
        Some(Ok(text)) => Some(text),
        Some(Err(_)) => return invalid("the Content-Type header is not ASCII text"),
    };
    let wanted = match query::add(raw.as_deref(), content_type) {
        Ok(wanted) => wanted,
        Err(error) => return invalid(error.to_string()),
    };
    let size = wanted.size.get();
    if size > state.body_limit {
        return status::respond(Outcome::TooLarge);
    }
    let Ok(length) = usize::try_from(size) else {
        return status::respond(Outcome::TooLarge);
    };
    // Twice `size` is taken now: the body, and what the use case reads back. Half of
    // it is the reservation the use case runs under (see `crate::budget`).
    let (_body_permit, reservation) = match state.budget.reserve(size).await {
        Ok(taken) => taken,
        Err(refused) => return status::respond(Outcome::Memory(refused)),
    };
    let bytes = match read_body(body, length).await {
        Ok(bytes) => bytes,
        Err(BodyError::Longer) => return status::respond(Outcome::BodyLongerThanSize),
        Err(BodyError::Unreadable) => return invalid("the body could not be read"),
    };
    let upload = Upload::new(id, wanted.size, bytes);
    let added = reservation
        .scope(grant.add(upload, wanted.media_type, wanted.file_name, wanted.origin))
        .await;
    status::respond(Outcome::Added(added))
}

async fn get_document(
    State(state): State<AppState>,
    Authed(grant): Authed,
    DocId(id): DocId,
) -> Reply {
    let fetched = grant.get(&id).await;
    status::respond(Outcome::Got {
        id,
        fetched,
        send_limit: state.send_timeout,
    })
}

async fn record(Authed(grant): Authed, DocId(id): DocId) -> Reply {
    status::respond(Outcome::Record(grant.record(&id).await))
}

async fn list(Authed(grant): Authed) -> Reply {
    status::respond(Outcome::Listed(grant.list().await))
}

async fn summaries(Authed(grant): Authed, RawQuery(raw): RawQuery) -> Reply {
    let wanted = match query::summaries(raw.as_deref()) {
        Ok(wanted) => wanted,
        Err(error) => return invalid(error.to_string()),
    };
    status::respond(Outcome::Summarized(
        grant.summaries(&wanted.start, wanted.size).await,
    ))
}

async fn link(
    Authed(grant): Authed,
    DocId(id): DocId,
    JsonBody(request): JsonBody<LinkRequestDto>,
) -> Reply {
    let uri = match parse::link_request(&request) {
        Ok(uri) => uri,
        Err(why) => return invalid(format!("the link is not valid: {why}")),
    };
    status::respond(Outcome::Linked(grant.link(&id, uri).await))
}

async fn unlink(Authed(grant): Authed, DocId(id): DocId, RawQuery(raw): RawQuery) -> Reply {
    let uri = match query::unlink(raw.as_deref()) {
        Ok(uri) => uri,
        Err(error) => return invalid(error.to_string()),
    };
    status::respond(Outcome::Linked(grant.unlink(&id, uri).await))
}

async fn remove(Authed(grant): Authed, DocId(id): DocId, RawQuery(raw): RawQuery) -> Reply {
    // The permission is asked for before anything else of the request is read, and a
    // token without it never reaches a use case.
    let deleting = match grant.may_delete() {
        Ok(deleting) => deleting,
        Err(forbidden) => return status::respond(Outcome::Forbidden(forbidden)),
    };
    let reason = match query::remove(raw.as_deref()) {
        Ok(reason) => reason,
        Err(error) => return invalid(error.to_string()),
    };
    status::respond(Outcome::Removed(deleting.remove(&id, reason).await))
}

async fn verify(Authed(grant): Authed, JsonBody(request): JsonBody<VerifyRequestDto>) -> Reply {
    let (level, set_aside) = match parse::verify_request(&request) {
        Ok(asked) => asked,
        Err(why) => return invalid(format!("the level is not valid: {why}")),
    };
    if set_aside {
        let deleting = match grant.may_delete() {
            Ok(deleting) => deleting,
            Err(forbidden) => return status::respond(Outcome::Forbidden(forbidden)),
        };
        status::respond(Outcome::Verified(deleting.verify_set_aside(level).await))
    } else {
        status::respond(Outcome::Verified(grant.verify(level).await))
    }
}

/// Writes one line for the request when it is over: the method, the matched route,
/// the status, how long it took and the space. Nothing of the URI past the matched
/// route, of the headers or of the body is read here.
async fn log(mut request: Request, next: Next) -> impl IntoResponse {
    let started = Instant::now();
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "-".to_owned(), |matched| matched.as_str().to_owned());
    let space = SpaceSlot::default();
    request.extensions_mut().insert(space.clone());
    let response = next.run(request).await;
    tracing::info!(
        method = %method,
        route = %route,
        status = response.status().as_u16(),
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        space = %space.get().unwrap_or_else(|| "-".to_owned()),
        "request"
    );
    response
}

/// The router of the server, with the timeout of a request and of a verify.
pub fn router(state: AppState, request_timeout: Duration, verify_timeout: Duration) -> Router {
    let requests = Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/documents", get(list))
        .route("/v1/summaries", get(summaries))
        .route(
            "/v1/documents/{id}",
            post(add).get(get_document).delete(remove),
        )
        .route("/v1/documents/{id}/record", get(record))
        .route("/v1/documents/{id}/links", post(link).delete(unlink))
        .layer(middleware::from_fn_with_state(
            request_timeout,
            status::deadline,
        ));
    let verifies =
        Router::new()
            .route("/v1/verify", post(verify))
            .layer(middleware::from_fn_with_state(
                verify_timeout,
                status::deadline,
            ));
    requests
        .merge(verifies)
        .fallback(status::not_found)
        .method_not_allowed_fallback(status::method_not_allowed)
        .layer(middleware::from_fn(log))
        .with_state(state)
}

/// Serves `router` on `listener` until `shutdown` completes, then waits for the
/// running requests for `grace` and returns; what is still running then is dropped.
///
/// A connection whose client does not read what is written to it for `stall_limit`
/// is closed (see [`crate::send::Stalls`]), so that a client that stops reading does
/// not keep a connection, and what was buffered for it, for ever.
///
/// # Errors
///
/// The error of the server, when it fails before it was told to stop.
pub async fn serve<L>(
    listener: L,
    router: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
    grace: Duration,
    stall_limit: Duration,
) -> std::io::Result<()>
where
    L: Listener,
    L::Addr: std::fmt::Debug,
{
    let stopping = Arc::new(Notify::new());
    let told = Arc::clone(&stopping);
    let listener = Stalls::new(listener, stall_limit);
    let server = axum::serve(listener, router).with_graceful_shutdown(async move {
        shutdown.await;
        told.notify_one();
    });
    tokio::select! {
        finished = std::future::IntoFuture::into_future(server) => finished,
        () = async {
            stopping.notified().await;
            tokio::time::sleep(grace).await;
        } => {
            tracing::warn!("the grace period is over; the requests still running are dropped");
            Ok(())
        }
    }
}
