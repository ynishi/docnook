//! What the server writes to its log while it answers requests: the route, the status
//! and the space, and nothing of the query, the token, the path or the body.
//!
//! This is a file of its own, with the one test in it, because the subscriber that
//! captures the log is installed for the thread of the test, and a callsite that
//! another test of the same process reached first, without a subscriber, is not
//! asked again.

mod support;

use std::io;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use support::{ALICE, Options, add, id_of, plain, request, send};
use tracing_subscriber::fmt::MakeWriter;

/// What the log wrote.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl io::Write for Capture {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .expect("the capture")
            .extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;

    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

#[tokio::test]
async fn the_log_has_the_route_and_not_the_query_the_token_or_the_path() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _installed = tracing::subscriber::set_default(subscriber);

    let (router, _) = plain(Options::default());
    let bytes = b"a document the log must not name";
    let path = format!("/v1/documents/{}", id_of(bytes));
    add(&router, ALICE, bytes).await;
    let removed = send(
        &router,
        request(
            Method::DELETE,
            &format!("{path}?reason=a-reason-that-is-private"),
            Some(ALICE),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let refused = send(
        &router,
        request(
            Method::GET,
            &format!("{path}?probe=a-query-that-is-private"),
            Some("a-token-that-must-not-be-logged"),
            Vec::new(),
        ),
    )
    .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);

    let log = String::from_utf8(capture.0.lock().expect("the capture").clone()).expect("text");
    assert!(log.contains("/v1/documents/{id}"), "{log}");
    assert!(log.contains("space=alpha"), "{log}");
    assert!(log.contains("status=201"), "{log}");
    assert!(log.contains("status=200"), "{log}");
    assert!(log.contains("status=401"), "{log}");
    for secret in [
        "a-reason-that-is-private",
        "a-query-that-is-private",
        "a-token-that-must-not-be-logged",
        ALICE,
        "Bearer",
        &id_of(bytes),
        "a document the log must not name",
    ] {
        assert!(!log.contains(secret), "the log has `{secret}`: {log}");
    }
}
