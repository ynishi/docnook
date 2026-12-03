//! The HTTP surface, in-process: a router over two spaces of memory, a request sent
//! with `tower::ServiceExt::oneshot`, and the answer read. Every path succeeds, every
//! row of the table of `docnook_server::status` that a request can reach is reached,
//! and what a token may do is what its grant says.

mod support;

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use bytes::Bytes;
use docnook_core::app::Location;
use docnook_core::domain::{
    Actor, Addition, ByteSize, DocumentId, Entry, EntryKind, MediaType, Timestamp, UnknownKind,
};
use docnook_core::infra::MemoryLocation;
use http_body_util::BodyExt;
use serde_json::json;
use support::{
    ALICE, BOB, Options, READER, add, add_request, get_request, id_of, plain, request, router_over,
    rows, send, send_unread, space,
};

fn path_of(bytes: &[u8]) -> String {
    format!("/v1/documents/{}", id_of(bytes))
}

fn added_entry(bytes: &[u8], size: u64) -> Entry {
    Entry::new(
        DocumentId::digest(bytes),
        Timestamp::from_unix_millis(1),
        Actor::new("seed").expect("actor"),
        EntryKind::Added(Addition::new(
            ByteSize::new(size),
            MediaType::new("text/plain").expect("media type"),
            None,
        )),
    )
    .expect("entry")
}

/// A router whose space `alpha` is the given location.
fn over(
    options: Options,
    alpha: MemoryLocation,
) -> (axum::Router, Arc<docnook_server::budget::Budget>) {
    let budget = Arc::new(docnook_server::budget::Budget::new(
        options.budget_bytes,
        options.budget_wait,
    ));
    let libraries = vec![
        space("alpha", alpha, &budget),
        space("beta", MemoryLocation::new(), &budget),
    ];
    (router_over(options, &budget, libraries, &rows()), budget)
}

#[tokio::test]
async fn the_health_check_needs_no_token() {
    let (router, _) = plain(Options::default());
    let answer = send(&router, request(Method::GET, "/healthz", None, Vec::new())).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(&answer.body[..], b"ok");
}

#[tokio::test]
async fn every_path_answers_its_success() {
    let (router, _) = plain(Options::default());
    let bytes = b"the bytes of a document".to_vec();
    let path = path_of(&bytes);

    let created = send(&router, add_request(ALICE, &bytes, "&file_name=a.txt")).await;
    assert_eq!(created.status, StatusCode::CREATED, "{created:?}");
    assert_eq!(created.header("location"), path);
    assert_eq!(created.json()["bytes"], "written");
    assert_eq!(created.json()["wrote"], "addition_and_origin");

    let again = send(&router, add_request(ALICE, &bytes, "")).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["bytes"], "already_intact");
    assert_eq!(again.json()["wrote"], "origin_only");
    assert_eq!(
        again.json()["record"]["origins"].as_array().map(Vec::len),
        Some(2)
    );

    let got = send(&router, get_request(ALICE, &path)).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(&got.body[..], &bytes[..]);
    assert_eq!(got.header("content-type"), "text/plain");
    assert_eq!(got.header("x-content-type-options"), "nosniff");
    assert_eq!(got.header("etag"), format!("\"{}\"", id_of(&bytes)));
    assert_eq!(got.header("cache-control"), "private, immutable");

    let record = send(&router, get_request(ALICE, &format!("{path}/record"))).await;
    assert_eq!(record.status, StatusCode::OK);
    assert_eq!(record.json()["completeness"], "complete");
    assert_eq!(record.json()["content"]["kind"], "stored");
    assert_eq!(record.json()["content"]["value"]["file_name"], "a.txt");

    let listed = send(&router, get_request(ALICE, "/v1/documents")).await;
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.json()["documents"], json!([id_of(&bytes)]));

    let linked = send(
        &router,
        request(
            Method::POST,
            &format!("{path}/links"),
            Some(ALICE),
            br#"{"uri":"https://example.org/a"}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(linked.status, StatusCode::OK, "{linked:?}");
    assert_eq!(linked.json()["links"], json!(["https://example.org/a"]));

    let unlinked = send(
        &router,
        request(
            Method::DELETE,
            &format!("{path}/links?uri=https%3A%2F%2Fexample.org%2Fa"),
            Some(ALICE),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(unlinked.status, StatusCode::OK, "{unlinked:?}");
    assert_eq!(unlinked.json()["links"], json!([]));

    let verified = send(
        &router,
        request(
            Method::POST,
            "/v1/verify",
            Some(ALICE),
            br#"{"level":{"kind":"content"}}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(verified.status, StatusCode::OK, "{verified:?}");
    assert_eq!(verified.json()["counts"]["healthy"], 1);
    assert_eq!(verified.json()["level"]["kind"], "content");

    let removed = send(
        &router,
        request(
            Method::DELETE,
            &format!("{path}?reason=no%20longer%20needed"),
            Some(ALICE),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{removed:?}");
    assert_eq!(removed.json()["kind"], "removed");

    let gone = send(&router, get_request(ALICE, &path)).await;
    assert_eq!(gone.status, StatusCode::GONE);
    assert_eq!(gone.json()["kind"], "not_stored");
    assert_eq!(gone.json()["content"]["kind"], "removed");
}

#[tokio::test]
async fn summaries_come_in_pages_that_say_what_follows() {
    let (router, _) = plain(Options::default());
    let documents: [&[u8]; 3] = [b"first", b"second", b"third"];
    for bytes in documents {
        add(&router, ALICE, bytes).await;
    }
    let mut ids: Vec<String> = documents.iter().map(|bytes| id_of(bytes)).collect();
    ids.sort();

    let first = send(&router, get_request(READER, "/v1/summaries?limit=2")).await;
    assert_eq!(first.status, StatusCode::OK, "{first:?}");
    assert_eq!(first.json()["summaries"].as_array().map(Vec::len), Some(2));
    assert_eq!(first.json()["summaries"][0]["document"], ids[0].as_str());
    assert_eq!(first.json()["summaries"][1]["document"], ids[1].as_str());
    assert_eq!(first.json()["summaries"][0]["content"]["kind"], "stored");
    assert_eq!(first.json()["summaries"][0]["completeness"], "complete");
    assert_eq!(
        first.json()["next"],
        json!({"kind": "after", "document": ids[1]})
    );

    let rest = send(
        &router,
        get_request(READER, &format!("/v1/summaries?after={}", ids[1])),
    )
    .await;
    assert_eq!(rest.status, StatusCode::OK, "{rest:?}");
    assert_eq!(rest.json()["summaries"].as_array().map(Vec::len), Some(1));
    assert_eq!(rest.json()["summaries"][0]["document"], ids[2].as_str());
    assert_eq!(rest.json()["next"], json!({"kind": "end"}));

    // Another space sees nothing of this one.
    let other = send(&router, get_request(BOB, "/v1/summaries")).await;
    assert_eq!(other.status, StatusCode::OK);
    assert_eq!(other.json()["summaries"], json!([]));
    assert_eq!(other.json()["next"], json!({"kind": "end"}));
}

#[tokio::test]
async fn a_summary_of_a_partial_record_says_so_and_passes_on_what_was_not_read() {
    let alpha = MemoryLocation::new();
    // An entry of a kind this version does not know.
    let bytes = b"a document with a later kind of entry";
    alpha.append(&added_entry(bytes, 5)).await.expect("seeded");
    alpha
        .append(
            &Entry::new(
                DocumentId::digest(bytes),
                Timestamp::from_unix_millis(2),
                Actor::new("seed").expect("actor"),
                EntryKind::Unknown {
                    kind: UnknownKind::new("future").expect("kind"),
                    payload: b"payload".to_vec(),
                },
            )
            .expect("entry"),
        )
        .await
        .expect("seeded");
    let (router, _) = over(Options::default(), alpha);

    let summaries = send(&router, get_request(ALICE, "/v1/summaries")).await;
    let record = send(
        &router,
        get_request(ALICE, &format!("{}/record", path_of(bytes))),
    )
    .await;
    assert_eq!(summaries.status, StatusCode::OK, "{summaries:?}");
    let row = &summaries.json()["summaries"][0];
    assert_eq!(row["completeness"], "partial");
    assert_eq!(row["unknown"], record.json()["unknown"]);
    assert_eq!(row["unreadable"], record.json()["unreadable"]);
    assert_eq!(row["conflicts"], record.json()["conflicts"]);
    assert_eq!(row["unknown"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn a_request_that_is_not_authenticated_is_401_whichever_way() {
    let (router, _) = plain(Options::default());
    let mut cases: Vec<axum::http::Request<Body>> = Vec::new();
    cases.push(request(Method::GET, "/v1/documents", None, Vec::new()));
    cases.push(
        axum::http::Request::builder()
            .uri("/v1/documents")
            .header(header::AUTHORIZATION, "Basic YWxpY2U6cHc=")
            .body(Body::empty())
            .expect("a request"),
    );
    cases.push(
        axum::http::Request::builder()
            .uri("/v1/documents")
            .header(header::AUTHORIZATION, "Bearer")
            .body(Body::empty())
            .expect("a request"),
    );
    cases.push(request(
        Method::GET,
        "/v1/documents",
        Some("a-token-that-is-not-in-the-table"),
        Vec::new(),
    ));
    cases.push(request(Method::GET, "/v1/summaries", None, Vec::new()));
    cases.push(request(
        Method::GET,
        "/v1/summaries?limit=many",
        Some("a-token-that-is-not-in-the-table"),
        Vec::new(),
    ));
    for case in cases {
        let answer = send(&router, case).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{answer:?}");
        assert_eq!(answer.code(), "unauthorized");
        assert_eq!(answer.header("www-authenticate"), "Bearer");
    }
}

#[tokio::test]
async fn a_token_that_may_not_delete_is_forbidden_and_no_use_case_runs() {
    let right = b"right bytes";
    let corrupt = MemoryLocation::new();
    // Bytes under a name they do not hash to, which only a set-aside would move.
    corrupt
        .create_bytes(
            &DocumentId::digest(right),
            Bytes::from_static(b"wrong bytes"),
        )
        .await
        .expect("seeded");
    let (router, _) = over(Options::default(), corrupt);
    let stored = b"a stored document";
    add(&router, ALICE, stored).await;

    let removal = send(
        &router,
        request(
            Method::DELETE,
            &format!("{}?reason=nothing", path_of(stored)),
            Some(READER),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(removal.status, StatusCode::FORBIDDEN);
    assert_eq!(removal.code(), "forbidden");
    // Nothing was written: the document is still stored, and has no removal.
    let record = send(
        &router,
        get_request(READER, &format!("{}/record", path_of(stored))),
    )
    .await;
    assert_eq!(record.json()["content"]["kind"], "stored");
    assert_eq!(record.json()["removals"], json!([]));

    let set_aside = send(
        &router,
        request(
            Method::POST,
            "/v1/verify",
            Some(READER),
            br#"{"level":{"kind":"content"},"set_aside":true}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(set_aside.status, StatusCode::FORBIDDEN);
    assert_eq!(set_aside.code(), "forbidden");

    // The same token may verify without setting aside, and the bytes were not moved.
    let report = send(
        &router,
        request(
            Method::POST,
            "/v1/verify",
            Some(READER),
            br#"{"level":{"kind":"content"}}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(report.status, StatusCode::OK);
    assert_eq!(report.json()["counts"]["corrupt"], 1);
    assert_eq!(report.json()["counts"]["set_aside_tried"], 0);
}

#[tokio::test]
async fn a_token_that_may_delete_sets_corrupt_bytes_aside_and_the_document_comes_back() {
    let right = b"right bytes";
    let corrupt = MemoryLocation::new();
    corrupt
        .create_bytes(
            &DocumentId::digest(right),
            Bytes::from_static(b"wrong bytes"),
        )
        .await
        .expect("seeded");
    let (router, _) = over(Options::default(), corrupt);

    // A corrupt object is neither replaced by an add nor deleted by a remove.
    let refused_add = send(&router, add_request(ALICE, right, "")).await;
    assert_eq!(refused_add.status, StatusCode::CONFLICT);
    assert_eq!(refused_add.code(), "corrupt");
    let refused_remove = send(
        &router,
        request(
            Method::DELETE,
            &format!("{}?reason=nothing", path_of(right)),
            Some(ALICE),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(refused_remove.status, StatusCode::CONFLICT);
    assert_eq!(refused_remove.code(), "corrupt");

    let report = send(
        &router,
        request(
            Method::POST,
            "/v1/verify",
            Some(ALICE),
            br#"{"level":{"kind":"content"},"set_aside":true}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(report.status, StatusCode::OK, "{report:?}");
    assert_eq!(report.json()["counts"]["set_aside_tried"], 1);
    assert_eq!(report.json()["lines"][0]["attempt"]["kind"], "moved");

    let added = send(&router, add_request(ALICE, right, "")).await;
    assert_eq!(added.status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_token_reaches_its_own_space_and_writes_its_own_actor() {
    let (router, _) = plain(Options::default());
    let bytes = b"a document of alpha";
    add(&router, ALICE, bytes).await;

    // Another token of the same space sees it; a token of another space does not.
    let same = send(&router, get_request(READER, "/v1/documents")).await;
    assert_eq!(same.json()["documents"], json!([id_of(bytes)]));
    let other = send(&router, get_request(BOB, "/v1/documents")).await;
    assert_eq!(other.json()["documents"], json!([]));
    let missing = send(&router, get_request(BOB, &path_of(bytes))).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["kind"], "not_stored");

    // It can add the same bytes to its own space, and the entry names its own actor.
    let theirs = send(&router, add_request(BOB, bytes, "")).await;
    assert_eq!(theirs.status, StatusCode::CREATED);
    let alpha = send(
        &router,
        get_request(ALICE, &format!("{}/record", path_of(bytes))),
    )
    .await;
    let beta = send(
        &router,
        get_request(BOB, &format!("{}/record", path_of(bytes))),
    )
    .await;
    assert_eq!(alpha.json()["origins"][0]["actor"], "alice");
    assert_eq!(beta.json()["origins"][0]["actor"], "bob");
    assert_eq!(alpha.json()["origins"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn a_request_that_is_not_valid_is_400() {
    let (router, _) = plain(Options::default());
    let bytes = b"some bytes".to_vec();
    let id = id_of(&bytes);
    let mut cases: Vec<(String, axum::http::Request<Body>)> = Vec::new();
    let post = |uri: String, body: &[u8]| request(Method::POST, &uri, Some(ALICE), body.to_vec());
    cases.push((
        "a path that is not an id".into(),
        request(
            Method::GET,
            "/v1/documents/sha256:abc",
            Some(ALICE),
            Vec::new(),
        ),
    ));
    cases.push((
        "an add without a size".into(),
        post(format!("/v1/documents/{id}?media_type=text/plain"), &bytes),
    ));
    cases.push((
        "an add with a parameter it does not take".into(),
        post(
            format!("/v1/documents/{id}?size=10&media_type=text/plain&x=1"),
            &bytes,
        ),
    ));
    cases.push((
        "an add with a size that is not a number".into(),
        post(
            format!("/v1/documents/{id}?size=ten&media_type=text/plain"),
            &bytes,
        ),
    ));
    cases.push((
        "an add with no media type at all".into(),
        post(format!("/v1/documents/{id}?size=10"), &bytes),
    ));
    cases.push((
        "an add with a size given twice".into(),
        post(
            format!("/v1/documents/{id}?size=10&size=10&media_type=text/plain"),
            &bytes,
        ),
    ));
    cases.push((
        "a fetched origin without a url".into(),
        post(
            format!(
                "/v1/documents/{id}?size=10&media_type=text/plain&origin=fetched&retrieved_at=1"
            ),
            &bytes,
        ),
    ));
    cases.push((
        "an origin that is not one".into(),
        post(
            format!("/v1/documents/{id}?size=10&media_type=text/plain&origin=guessed"),
            &bytes,
        ),
    ));
    cases.push((
        "an origin by hand with a url".into(),
        post(
            format!(
                "/v1/documents/{id}?size=10&media_type=text/plain&url=https%3A%2F%2Fexample.org"
            ),
            &bytes,
        ),
    ));
    cases.push((
        "a link that is not JSON".into(),
        post(format!("/v1/documents/{id}/links"), b"not json"),
    ));
    cases.push((
        "a link that is not a URI".into(),
        post(
            format!("/v1/documents/{id}/links"),
            br#"{"uri":"no scheme"}"#,
        ),
    ));
    cases.push((
        "an unlink without a link".into(),
        request(
            Method::DELETE,
            &format!("/v1/documents/{id}/links"),
            Some(ALICE),
            Vec::new(),
        ),
    ));
    cases.push((
        "a remove without a reason".into(),
        request(
            Method::DELETE,
            &format!("/v1/documents/{id}"),
            Some(ALICE),
            Vec::new(),
        ),
    ));
    for (what, uri) in [
        (
            "summaries after something that is not an id",
            "/v1/summaries?after=sha256:abc",
        ),
        (
            "summaries with a limit that is not a number",
            "/v1/summaries?limit=many",
        ),
        ("summaries with a limit of 0", "/v1/summaries?limit=0"),
        (
            "summaries with a limit over the most",
            "/v1/summaries?limit=201",
        ),
        (
            "summaries with a limit given twice",
            "/v1/summaries?limit=1&limit=2",
        ),
        (
            "summaries with a parameter it does not take",
            "/v1/summaries?size=1",
        ),
    ] {
        cases.push((
            what.into(),
            request(Method::GET, uri, Some(ALICE), Vec::new()),
        ));
    }
    cases.push((
        "a verify of a part that is not one".into(),
        post(
            "/v1/verify".into(),
            br#"{"level":{"kind":"sample","part":3,"of":2}}"#,
        ),
    ));
    cases.push((
        "a verify with no level".into(),
        post("/v1/verify".into(), br#"{"set_aside":false}"#),
    ));
    for (what, case) in cases {
        let answer = send(&router, case).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{what}: {answer:?}");
        assert_eq!(answer.code(), "invalid", "{what}");
    }
}

#[tokio::test]
async fn a_media_type_can_come_from_the_content_type_of_the_request() {
    let (router, _) = plain(Options::default());
    let bytes = b"# a note";
    let answer = send(
        &router,
        axum::http::Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/v1/documents/{}?size={}",
                id_of(bytes),
                bytes.len()
            ))
            .header(header::AUTHORIZATION, format!("Bearer {ALICE}"))
            .header(header::CONTENT_TYPE, "Text/Markdown; charset=utf-8")
            .body(Body::from(bytes.to_vec()))
            .expect("a request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{answer:?}");
    let got = send(&router, get_request(ALICE, &path_of(bytes))).await;
    assert_eq!(got.header("content-type"), "text/markdown");
}

#[tokio::test]
async fn a_content_type_that_is_not_ascii_is_a_400_naming_the_header_and_not_an_absent_one() {
    let (router, _) = plain(Options::default());
    let bytes = b"# a note";
    let answer = send(
        &router,
        axum::http::Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/v1/documents/{}?size={}",
                id_of(bytes),
                bytes.len()
            ))
            .header(header::AUTHORIZATION, format!("Bearer {ALICE}"))
            .header(
                header::CONTENT_TYPE,
                axum::http::HeaderValue::from_bytes(b"text/pl\xe9in").expect("a header value"),
            )
            .body(Body::from(bytes.to_vec()))
            .expect("a request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{answer:?}");
    assert_eq!(answer.code(), "invalid");
    let message = answer.json()["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(message.contains("Content-Type"), "{message}");
    assert!(!message.contains("media_type"), "{message}");
    // Nothing was added.
    let listed = send(&router, get_request(ALICE, "/v1/documents")).await;
    assert_eq!(listed.json()["documents"], json!([]));
}

#[tokio::test]
async fn a_size_over_the_limit_is_413_before_the_body_is_read() {
    let options = Options {
        body_limit: 1024,
        ..Options::default()
    };
    let (router, budget) = plain(options);
    let answer = send(
        &router,
        request(
            Method::POST,
            &format!(
                "/v1/documents/{}?size=1025&media_type=text/plain",
                id_of(b"x")
            ),
            Some(ALICE),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(answer.code(), "too_large");
    assert_eq!(budget.available(), 64 * 1024 * 1024);
}

#[tokio::test]
async fn twice_the_size_over_the_memory_budget_is_413() {
    let options = Options {
        budget_bytes: 4096,
        ..Options::default()
    };
    let (router, _) = plain(options);
    let bytes = vec![1_u8; 3000];
    let answer = send(&router, add_request(ALICE, &bytes, "")).await;
    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE, "{answer:?}");
    assert_eq!(answer.code(), "too_large");
}

#[tokio::test]
async fn a_body_that_is_not_what_was_claimed_is_422() {
    let (router, _) = plain(Options::default());
    let bytes = b"0123456789".to_vec();
    let id = id_of(&bytes);

    let longer = send(
        &router,
        request(
            Method::POST,
            &format!("/v1/documents/{id}?size=5&media_type=text/plain"),
            Some(ALICE),
            bytes.clone(),
        ),
    )
    .await;
    assert_eq!(longer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(longer.code(), "size_mismatch");

    let shorter = send(
        &router,
        request(
            Method::POST,
            &format!("/v1/documents/{id}?size=20&media_type=text/plain"),
            Some(ALICE),
            bytes.clone(),
        ),
    )
    .await;
    assert_eq!(shorter.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(shorter.code(), "size_mismatch");

    let other = send(
        &router,
        request(
            Method::POST,
            &format!(
                "/v1/documents/{}?size=10&media_type=text/plain",
                id_of(b"another")
            ),
            Some(ALICE),
            bytes.clone(),
        ),
    )
    .await;
    assert_eq!(other.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(other.code(), "digest_mismatch");

    let itself = send(
        &router,
        add_request(
            ALICE,
            &bytes,
            &format!("&origin=derived&from={id}&tool=t&version=1"),
        ),
    )
    .await;
    assert_eq!(itself.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(itself.code(), "derived_from_itself");

    // None of them wrote anything.
    let listed = send(&router, get_request(ALICE, "/v1/documents")).await;
    assert_eq!(listed.json()["documents"], json!([]));
}

#[tokio::test]
async fn a_link_on_a_document_that_is_not_stored_is_409() {
    let (router, _) = plain(Options::default());
    let answer = send(
        &router,
        request(
            Method::POST,
            &format!("{}/links", path_of(b"never added")),
            Some(ALICE),
            br#"{"uri":"https://example.org/a"}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.code(), "not_stored");
}

#[tokio::test]
async fn a_get_says_why_there_are_no_bytes() {
    let absent = send(
        &plain(Options::default()).0,
        get_request(ALICE, &path_of(b"nothing")),
    )
    .await;
    assert_eq!(absent.status, StatusCode::NOT_FOUND);
    assert_eq!(absent.json()["kind"], "not_stored");
    assert_eq!(absent.json()["content"]["kind"], "absent");

    // The record says stored and the place has no bytes.
    let missing_bytes = b"recorded and gone";
    let location = MemoryLocation::new();
    location
        .append(&added_entry(missing_bytes, 17))
        .await
        .expect("seeded");
    // The record says stored and the bytes under the name are not those.
    let wrong_bytes = b"recorded and wrong";
    location
        .append(&added_entry(wrong_bytes, 18))
        .await
        .expect("seeded");
    location
        .create_bytes(
            &DocumentId::digest(wrong_bytes),
            Bytes::from_static(b"not those"),
        )
        .await
        .expect("seeded");
    let (router, _) = over(Options::default(), location);

    let missing = send(&router, get_request(ALICE, &path_of(missing_bytes))).await;
    assert_eq!(missing.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(missing.json()["kind"], "missing");
    let corrupt = send(&router, get_request(ALICE, &path_of(wrong_bytes))).await;
    assert_eq!(corrupt.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(corrupt.json()["kind"], "corrupt");
}

#[tokio::test]
async fn a_record_that_could_not_be_read_whole_says_so_and_passes_the_rest_on() {
    let bytes = b"a document with a future entry";
    let location = MemoryLocation::new();
    location
        .append(
            &Entry::new(
                DocumentId::digest(bytes),
                Timestamp::from_unix_millis(2),
                Actor::new("later").expect("actor"),
                EntryKind::Unknown {
                    kind: UnknownKind::new("future").expect("kind"),
                    payload: vec![1, 2, 3],
                },
            )
            .expect("entry"),
        )
        .await
        .expect("seeded");
    let (router, _) = over(Options::default(), location);
    add(&router, ALICE, bytes).await;

    let record = send(
        &router,
        get_request(ALICE, &format!("{}/record", path_of(bytes))),
    )
    .await;
    assert_eq!(record.status, StatusCode::OK);
    assert_eq!(record.json()["completeness"], "partial");
    assert_eq!(record.json()["unknown"][0]["kind"], "future");
    assert_eq!(record.json()["unknown"][0]["actor"], "later");
    assert_eq!(record.json()["unknown"][0]["payload"], "AQID");
    // The rest of the record is what the entries this version reads say.
    assert_eq!(record.json()["content"]["kind"], "stored");
}

#[tokio::test]
async fn memory_that_is_in_use_is_503_and_comes_back() {
    let options = Options {
        budget_bytes: 16 * 1024,
        budget_wait: Duration::from_millis(50),
        ..Options::default()
    };
    let (router, budget) = plain(options);
    let bytes = vec![9_u8; 4096];
    add(&router, ALICE, &bytes).await;
    assert_eq!(budget.available(), 16 * 1024);

    let hold = budget.take(16 * 1024).await.expect("all of it");
    let read = send(&router, get_request(ALICE, &path_of(&bytes))).await;
    assert_eq!(read.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(read.code(), "unavailable");
    assert!(!read.header("retry-after").is_empty());
    let write = send(&router, add_request(ALICE, b"another document", "")).await;
    assert_eq!(write.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(write.code(), "busy");
    assert!(!write.header("retry-after").is_empty());

    drop(hold);
    let read = send(&router, get_request(ALICE, &path_of(&bytes))).await;
    assert_eq!(read.status, StatusCode::OK);
    // The body was sent whole, so what the bytes counted is back, though the answer
    // that holds the copy of them is still here.
    assert_eq!(budget.available(), 16 * 1024);
    drop(read);
    assert_eq!(budget.available(), 16 * 1024);
}

#[tokio::test]
async fn a_body_read_slower_than_the_send_timeout_gives_its_memory_back_and_ends_in_an_error() {
    let options = Options {
        budget_bytes: 2 * 1024 * 1024,
        send_timeout: Duration::from_millis(150),
        ..Options::default()
    };
    let (router, budget) = plain(options);
    let bytes = vec![8_u8; 200 * 1024];
    add(&router, ALICE, &bytes).await;
    assert_eq!(budget.available(), 2 * 1024 * 1024);

    let (status, response) = send_unread(&router, get_request(ALICE, &path_of(&bytes))).await;
    assert_eq!(status, StatusCode::OK);
    // The answer holds the bytes, and with them the memory they count.
    assert_eq!(budget.available(), 2 * 1024 * 1024 - 200 * 1024);

    // A first piece is read in time, and the reader then stops reading.
    let mut body = response.into_body();
    let first = body
        .frame()
        .await
        .expect("a frame")
        .expect("in time")
        .into_data()
        .expect("data");
    assert_eq!(first.len(), 64 * 1024);
    assert_eq!(budget.available(), 2 * 1024 * 1024 - 200 * 1024);
    tokio::time::sleep(Duration::from_millis(500)).await;

    // The limit is over: the bytes are dropped and what they counted is back though
    // the body was never read to its end, and the body ends with an error.
    assert_eq!(budget.available(), 2 * 1024 * 1024);
    let next = body.frame().await.expect("an error, not an end");
    assert!(next.is_err(), "{next:?}");
}

#[tokio::test]
async fn a_body_that_is_read_in_time_is_whole_and_gives_its_memory_back_at_its_last_piece() {
    let (router, budget) = plain(Options::default());
    let bytes = vec![9_u8; 150 * 1024];
    add(&router, ALICE, &bytes).await;
    let (_, response) = send_unread(&router, get_request(ALICE, &path_of(&bytes))).await;
    let held = budget.available();
    assert_eq!(held, 64 * 1024 * 1024 - 150 * 1024);
    let mut body = response.into_body();
    let mut length = 0;
    let mut pieces = 0;
    while let Some(frame) = body.frame().await {
        length += frame.expect("in time").into_data().expect("data").len();
        pieces += 1;
    }
    assert_eq!(length, bytes.len());
    assert_eq!(pieces, 3);
    assert_eq!(budget.available(), 64 * 1024 * 1024);
}

#[tokio::test]
async fn bytes_longer_than_the_whole_budget_are_500_and_not_a_413() {
    let options = Options {
        budget_bytes: 4096,
        ..Options::default()
    };
    let bytes = vec![7_u8; 8192];
    let location = MemoryLocation::new();
    location
        .create_bytes(&DocumentId::digest(&bytes), Bytes::from(bytes.clone()))
        .await
        .expect("seeded");
    location
        .append(&added_entry(&bytes, 8192))
        .await
        .expect("seeded");
    let (router, _) = over(options, location);
    let answer = send(&router, get_request(ALICE, &path_of(&bytes))).await;
    assert_eq!(
        answer.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{answer:?}"
    );
    assert_eq!(answer.code(), "internal");
}

#[tokio::test]
async fn a_verify_that_runs_out_of_time_is_503_timeout() {
    let options = Options {
        verify_timeout: Duration::from_millis(1),
        ..Options::default()
    };
    let (router, _) = plain(options);
    // Hashing this takes longer than the verify may.
    add(&router, ALICE, &vec![3_u8; 4 * 1024 * 1024]).await;
    let answer = send(
        &router,
        request(
            Method::POST,
            "/v1/verify",
            Some(ALICE),
            br#"{"level":{"kind":"content"}}"#.to_vec(),
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE, "{answer:?}");
    assert_eq!(answer.code(), "timeout");
    assert!(!answer.header("retry-after").is_empty());
}

/// A body that never ends.
struct Never;

impl http_body::Body for Never {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Bytes>, io::Error>>> {
        Poll::Pending
    }
}

#[tokio::test]
async fn a_request_that_runs_out_of_time_is_503_timeout_and_gives_its_memory_back() {
    let options = Options {
        request_timeout: Duration::from_millis(100),
        ..Options::default()
    };
    let (router, budget) = plain(options);
    let answer = send(
        &router,
        axum::http::Request::builder()
            .method(Method::POST)
            .uri(format!(
                "/v1/documents/{}?size=4096&media_type=text/plain",
                id_of(b"x")
            ))
            .header(header::AUTHORIZATION, format!("Bearer {ALICE}"))
            .body(Body::new(Never))
            .expect("a request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.code(), "timeout");
    assert_eq!(budget.available(), 64 * 1024 * 1024);
}

#[tokio::test]
async fn a_path_that_is_no_route_and_a_method_that_is_not_taken_are_told() {
    let (router, _) = plain(Options::default());
    let nowhere = send(&router, get_request(ALICE, "/v2/documents")).await;
    assert_eq!(nowhere.status, StatusCode::NOT_FOUND);
    assert_eq!(nowhere.code(), "not_found");
    let method = send(
        &router,
        request(Method::PUT, &path_of(b"x"), Some(ALICE), Vec::new()),
    )
    .await;
    assert_eq!(method.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(method.code(), "method_not_allowed");
}
