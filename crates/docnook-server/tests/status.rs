//! The table of `docnook_server::status`: every outcome that a request can end in, with
//! the status and the code it has, including the ones that a request over memory cannot
//! reach (a place that is denied, a read-back that fails). The place's own words never
//! reach the body.

use std::time::Duration;

use axum::body::to_bytes;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use docnook_core::app::{
    AddError, DigestError, Fetched, GetError, LinkError, LocationError, LocationErrorKind,
    RemoveError, VerifyError,
};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Content, Decoded, DocumentId, Entry, EntryError, EntryKind,
    MediaType, Reason, Record, TimeError, Timestamp,
};
use docnook_server::budget::BudgetRefused;
use docnook_server::status::{Invalid, Outcome, respond};
use docnook_server::tokens::{Forbidden, Refused};

/// How long a body of a get may take to be sent, where a test does not care.
const SEND: Duration = Duration::from_secs(5);

struct Seen {
    status: StatusCode,
    headers: HeaderMap,
    json: serde_json::Value,
}

impl Seen {
    fn code(&self) -> &str {
        self.json["code"].as_str().unwrap_or_default()
    }

    fn kind(&self) -> &str {
        self.json["kind"].as_str().unwrap_or_default()
    }
}

async fn seen(outcome: Outcome) -> Seen {
    let (parts, body) = respond(outcome).into_response().into_parts();
    let body = to_bytes(body, usize::MAX).await.expect("a body");
    let json = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null)
    };
    Seen {
        status: parts.status,
        headers: parts.headers,
        json,
    }
}

/// What a row of the table says: the status and the code.
async fn expect(outcome: Outcome, status: StatusCode, code: &str) -> Seen {
    let seen = seen(outcome).await;
    assert_eq!(seen.status, status, "{:?}", seen.json);
    assert_eq!(seen.code(), code, "{:?}", seen.json);
    seen
}

fn id(n: u8) -> DocumentId {
    DocumentId::from_bytes([n; 32])
}

fn place_error(kind: LocationErrorKind) -> LocationError {
    LocationError::new(
        kind,
        "the-private-host.example failed with the-secret-detail",
    )
}

const KINDS: [(LocationErrorKind, StatusCode, &str); 3] = [
    (
        LocationErrorKind::Unavailable,
        StatusCode::SERVICE_UNAVAILABLE,
        "unavailable",
    ),
    (
        LocationErrorKind::Denied,
        StatusCode::BAD_GATEWAY,
        "store_denied",
    ),
    (
        LocationErrorKind::Other,
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    ),
];

fn record_of(kinds: Vec<EntryKind>) -> Record {
    let items = kinds.into_iter().enumerate().map(|(n, kind)| {
        Decoded::Entry(
            Entry::new(
                id(1),
                Timestamp::from_unix_millis(i64::try_from(n).expect("small")),
                Actor::new("a").expect("actor"),
                kind,
            )
            .expect("entry"),
        )
    });
    Record::fold(id(1), items)
}

fn added() -> EntryKind {
    EntryKind::Added(Addition::new(
        ByteSize::new(5),
        MediaType::new("text/plain").expect("media type"),
        None,
    ))
}

fn removed() -> EntryKind {
    EntryKind::Removed(Reason::new("gone").expect("reason"))
}

fn set_aside() -> EntryKind {
    EntryKind::SetAside { actual: id(9) }
}

#[tokio::test]
async fn what_the_request_got_wrong_or_may_not_do() {
    let invalid = expect(
        Outcome::Invalid(Invalid::new("the parameter `size` is needed")),
        StatusCode::BAD_REQUEST,
        "invalid",
    )
    .await;
    assert_eq!(invalid.json["message"], "the parameter `size` is needed");

    for refused in [Refused::Missing, Refused::Malformed, Refused::Unknown] {
        let seen = expect(
            Outcome::Refused(refused),
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        )
        .await;
        assert_eq!(seen.headers["www-authenticate"], "Bearer");
        // Which way it was refused is not told.
        assert_eq!(seen.json["message"], "the request is not authenticated");
    }
    expect(
        Outcome::Forbidden(Forbidden),
        StatusCode::FORBIDDEN,
        "forbidden",
    )
    .await;
    expect(
        Outcome::TooLarge,
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
    )
    .await;
    expect(
        Outcome::BodyLongerThanSize,
        StatusCode::UNPROCESSABLE_ENTITY,
        "size_mismatch",
    )
    .await;
    expect(Outcome::NotFound, StatusCode::NOT_FOUND, "not_found").await;
    expect(
        Outcome::MethodNotAllowed,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
    )
    .await;
}

#[tokio::test]
async fn memory_and_time() {
    let busy = expect(
        Outcome::Memory(BudgetRefused::Busy),
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
    )
    .await;
    assert!(busy.headers.contains_key("retry-after"));
    expect(
        Outcome::Memory(BudgetRefused::TooLarge),
        StatusCode::PAYLOAD_TOO_LARGE,
        "too_large",
    )
    .await;
    let timeout = expect(Outcome::Timeout, StatusCode::SERVICE_UNAVAILABLE, "timeout").await;
    assert!(timeout.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn every_error_of_an_add() {
    expect(
        Outcome::Added(Err(AddError::DigestMismatch {
            claimed: id(1),
            actual: id(2),
        })),
        StatusCode::UNPROCESSABLE_ENTITY,
        "digest_mismatch",
    )
    .await;
    expect(
        Outcome::Added(Err(AddError::SizeMismatch {
            claimed: ByteSize::new(5),
            actual: 6,
        })),
        StatusCode::UNPROCESSABLE_ENTITY,
        "size_mismatch",
    )
    .await;
    expect(
        Outcome::Added(Err(AddError::CorruptInLocation { id: id(1) })),
        StatusCode::CONFLICT,
        "corrupt",
    )
    .await;
    expect(
        Outcome::Added(Err(AddError::ReadBackMismatch { id: id(1) })),
        StatusCode::BAD_GATEWAY,
        "read_back_mismatch",
    )
    .await;
    expect(
        Outcome::Added(Err(AddError::Entry(EntryError::DerivedFromSelf))),
        StatusCode::UNPROCESSABLE_ENTITY,
        "derived_from_itself",
    )
    .await;
    expect(
        Outcome::Added(Err(AddError::Time(TimeError::Exhausted {
            last: Timestamp::from_unix_millis(i64::MAX),
        }))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;
    expect(
        Outcome::Added(Err(AddError::Digest(DigestError::new("stopped")))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;
    for (kind, status, code) in KINDS {
        expect(
            Outcome::Added(Err(AddError::Location(place_error(kind)))),
            status,
            code,
        )
        .await;
    }
}

#[tokio::test]
async fn a_get_of_bytes_has_the_media_type_of_the_add_it_carries_and_its_headers() {
    let stored = record_of(vec![added()]);
    let Content::Stored(addition) = stored.content().clone() else {
        panic!("the record says stored");
    };
    let (parts, body) = respond(Outcome::Got {
        id: id(1),
        fetched: Ok(Fetched::Bytes {
            bytes: bytes::Bytes::from_static(b"hello"),
            added: addition,
        }),
        send_limit: SEND,
    })
    .into_response()
    .into_parts();
    assert_eq!(parts.status, StatusCode::OK);
    assert_eq!(parts.headers["content-type"], "text/plain");
    assert_eq!(parts.headers["x-content-type-options"], "nosniff");
    assert_eq!(parts.headers["cache-control"], "private, immutable");
    assert_eq!(parts.headers["etag"], format!("\"{}\"", id(1)).as_str());
    assert_eq!(
        &to_bytes(body, usize::MAX).await.expect("a body")[..],
        b"hello"
    );
}

#[tokio::test]
async fn what_a_get_found() {
    let stored = record_of(vec![added()]);
    let Content::Stored(addition) = stored.content().clone() else {
        panic!("the record says stored");
    };
    let gone = record_of(vec![added(), removed()]);
    let aside = record_of(vec![added(), set_aside()]);
    let empty = record_of(vec![]);

    let cases = [
        (
            Fetched::NotStored(empty.content().clone()),
            StatusCode::NOT_FOUND,
        ),
        (
            Fetched::NotStored(aside.content().clone()),
            StatusCode::NOT_FOUND,
        ),
        (Fetched::NotStored(gone.content().clone()), StatusCode::GONE),
        (
            Fetched::Missing(addition.clone()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            Fetched::Corrupt(addition),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ];
    let kinds = [
        "not_stored",
        "not_stored",
        "not_stored",
        "missing",
        "corrupt",
    ];
    for ((fetched, status), kind) in cases.into_iter().zip(kinds) {
        let seen = seen(Outcome::Got {
            id: id(1),
            fetched: Ok(fetched),
            send_limit: SEND,
        })
        .await;
        assert_eq!(seen.status, status, "{:?}", seen.json);
        assert_eq!(seen.kind(), kind, "{:?}", seen.json);
    }
    // The body says which state a removal left, so that 410 is read as removed.
    let removed_body = seen(Outcome::Got {
        id: id(1),
        fetched: Ok(Fetched::NotStored(gone.content().clone())),
        send_limit: SEND,
    })
    .await;
    assert_eq!(removed_body.json["content"]["kind"], "removed");

    expect(
        Outcome::Got {
            id: id(1),
            fetched: Err(GetError::Digest(DigestError::new("stopped"))),
            send_limit: SEND,
        },
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;
    for (kind, status, code) in KINDS {
        expect(
            Outcome::Got {
                id: id(1),
                fetched: Err(GetError::Location(place_error(kind))),
                send_limit: SEND,
            },
            status,
            code,
        )
        .await;
    }
}

#[tokio::test]
async fn every_error_of_a_link_a_remove_a_verify_a_record_and_a_list() {
    expect(
        Outcome::Linked(Err(LinkError::NotStored {
            content: Content::Absent,
        })),
        StatusCode::CONFLICT,
        "not_stored",
    )
    .await;
    expect(
        Outcome::Linked(Err(LinkError::Entry(EntryError::DerivedFromSelf))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;
    expect(
        Outcome::Linked(Err(LinkError::Time(TimeError::Exhausted {
            last: Timestamp::from_unix_millis(i64::MAX),
        }))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;

    expect(
        Outcome::Removed(Err(RemoveError::Corrupt { id: id(1) })),
        StatusCode::CONFLICT,
        "corrupt",
    )
    .await;
    expect(
        Outcome::Removed(Err(RemoveError::Entry(EntryError::DerivedFromSelf))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;
    expect(
        Outcome::Removed(Err(RemoveError::Time(TimeError::Exhausted {
            last: Timestamp::from_unix_millis(i64::MAX),
        }))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;
    expect(
        Outcome::Removed(Err(RemoveError::Digest(DigestError::new("stopped")))),
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
    )
    .await;

    for (kind, status, code) in KINDS {
        expect(
            Outcome::Linked(Err(LinkError::Location(place_error(kind)))),
            status,
            code,
        )
        .await;
        expect(
            Outcome::Removed(Err(RemoveError::Location(place_error(kind)))),
            status,
            code,
        )
        .await;
        expect(
            Outcome::Verified(Err(VerifyError::Location(place_error(kind)))),
            status,
            code,
        )
        .await;
        expect(Outcome::Record(Err(place_error(kind))), status, code).await;
        expect(Outcome::Listed(Err(place_error(kind))), status, code).await;
        expect(Outcome::Summarized(Err(place_error(kind))), status, code).await;
    }
}

#[tokio::test]
async fn a_place_that_is_unavailable_may_be_tried_again_and_one_that_refuses_may_not() {
    let unavailable = seen(Outcome::Record(Err(place_error(
        LocationErrorKind::Unavailable,
    ))))
    .await;
    assert!(unavailable.headers.contains_key("retry-after"));
    let denied = seen(Outcome::Record(Err(place_error(LocationErrorKind::Denied)))).await;
    assert!(!denied.headers.contains_key("retry-after"));
}

#[tokio::test]
async fn what_the_place_said_never_reaches_the_client() {
    let mut outcomes = vec![
        Outcome::Added(Err(AddError::Location(place_error(
            LocationErrorKind::Other,
        )))),
        Outcome::Added(Err(AddError::Location(place_error(
            LocationErrorKind::Denied,
        )))),
        Outcome::Added(Err(AddError::Location(place_error(
            LocationErrorKind::Unavailable,
        )))),
        Outcome::Removed(Err(RemoveError::Location(place_error(
            LocationErrorKind::Other,
        )))),
    ];
    outcomes.push(Outcome::Record(Err(place_error(LocationErrorKind::Other))));
    for outcome in outcomes {
        let seen = seen(outcome).await;
        let text = seen.json.to_string();
        assert!(!text.contains("the-private-host"), "{text}");
        assert!(!text.contains("the-secret-detail"), "{text}");
    }
}
