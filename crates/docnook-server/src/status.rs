//! What a result is, in HTTP: the one place that says which status, which code and
//! which body each outcome of a request has.
//!
//! [`respond`] is a `match` over [`Outcome`], and every arm of it is a `match` over
//! the variants of the error or the result it is given, none of them with a catch-all,
//! so a variant that a use case adds stops this module compiling until it is given a
//! status. Nothing else in the crate builds a status line: `arch-lint.toml` keeps
//! `StatusCode` and the response types out of `http`, and the handlers return the
//! [`Reply`] that this module makes.
//!
//! A [`LocationError`] is told by its [kind](LocationErrorKind) and by nothing else:
//! no source is downcast, no message is read. What the place said is written to the
//! log (kind and source), never to the client, whose message is the fixed sentence of
//! the code.
//!
//! # The table
//!
//! | outcome | status | `code` |
//! |---|---|---|
//! | a query, a path or a JSON value that is wrong | 400 | `invalid` |
//! | [`Refused`] (missing, malformed, unknown) | 401, `WWW-Authenticate: Bearer` | `unauthorized` |
//! | deleting without the permission | 403 | `forbidden` |
//! | `size` over the body limit, or twice `size` over the memory budget | 413 | `too_large` |
//! | the body is longer than `size` | 422 | `size_mismatch` |
//! | a request or a verify that ran out of time | 503, `Retry-After` | `timeout` |
//! | the memory budget is in use (an add) | 503, `Retry-After` | `busy` |
//! | [`AddError::DigestMismatch`] | 422 | `digest_mismatch` |
//! | [`AddError::SizeMismatch`] | 422 | `size_mismatch` |
//! | [`AddError::Entry`] (a derived origin that names itself) | 422 | `derived_from_itself` |
//! | [`AddError::CorruptInLocation`], [`RemoveError::Corrupt`] | 409 | `corrupt` |
//! | [`LinkError::NotStored`] | 409 | `not_stored` |
//! | [`Fetched::NotStored`], the content absent or set aside | 404, body [`FetchedDto`] | kind `not_stored` (content kind `absent` or `set_aside`) |
//! | [`Fetched::NotStored`], the content removed | 410, body [`FetchedDto`] | kind `not_stored` (content kind `removed`) |
//! | [`Fetched::Missing`] | 500, body [`FetchedDto`] | kind `missing` |
//! | [`Fetched::Corrupt`] | 500, body [`FetchedDto`] | kind `corrupt` |
//! | [`AddError::ReadBackMismatch`] | 502 | `read_back_mismatch` |
//! | a [`LocationError`] of kind `Unavailable` (in any use case, and a failed listing for a verify) | 503, `Retry-After` | `unavailable` |
//! | a [`LocationError`] of kind `Denied` | 502 | `store_denied` |
//! | a [`LocationError`] of kind `Other`, a [`DigestError`](docnook_core::app::DigestError), a [`TimeError`](docnook_core::domain::TimeError), an [`EntryError`] of a link or a removal | 500 | `internal` |
//! | a path that is no route, a method that is not the route's | 404, 405 | `not_found`, `method_not_allowed` |
//!
//! A success is 200, with the body of its shape from [`docnook_core::api`]; an add
//! that wrote the bytes ([`BytesWrite::Written`]) is 201 with the `Location` of the
//! document. The body of an error is an [`ErrorDto`](docnook_core::api::ErrorDto);
//! the four rows with a [`FetchedDto`] body say what was found, and its `kind` is
//! their code. There is no code `removed`: a get of a document that is not stored
//! is 404 or 410 with the same body kind, `not_stored`, and it is the status that
//! tells a document that was removed (410, and `content.kind` is `removed`) from one
//! that was never added or whose bytes were set aside (404).
//!
//! The 413 and the 503 `busy` are the answer to [`BudgetRefused`] for the one thing
//! the handler decides itself, the add's body. What the budget refuses a use case is
//! a [`LocationError`] already (see [`crate::places`]) and is told by its kind here.
//!
//! # Headers of a success
//!
//! A get answers with the bytes, the media type of the add that `Fetched::Bytes`
//! carries as `Content-Type`, `X-Content-Type-Options: nosniff` (the bytes are
//! untrusted and are never interpreted), `ETag: "<id>"` (the id is the digest of the
//! bytes) and `Cache-Control: private, immutable`. The body is a [`crate::send::Bounded`]:
//! it has to be sent within the send timeout, or what it counted is let go and the
//! connection is dropped when it next asks for the body (see [`crate::send`]).

use std::error::Error;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use docnook_core::api::{FetchedDto, from_domain};
use docnook_core::app::{
    AddError, Added, BytesWrite, Fetched, GetError, LinkError, LocationError, LocationErrorKind,
    RemoveError, Removed, Report, VerifyError,
};
use docnook_core::domain::{Addition, Content, DocumentId, EntryError, Record, Recorded};
use serde::Serialize;

use crate::budget::BudgetRefused;
use crate::send::Bounded;
use crate::tokens::{Forbidden, Refused};

/// The seconds a client is told to wait before it tries again.
const RETRY_AFTER_SECS: &str = "5";

/// A response that [`respond`] made.
#[derive(Debug)]
pub struct Reply(Response);

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        self.0
    }
}

/// A query, a path or a JSON value that is wrong, with a sentence that says which.
/// The sentence names the parameter and the rule, and never repeats the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(String);

impl Invalid {
    /// A refusal that says `message`.
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// What happened to a request, as far as its response goes.
#[derive(Debug)]
pub enum Outcome {
    /// `/healthz`: the process is up.
    Healthy,
    /// No route has this path.
    NotFound,
    /// The route has no handler for this method.
    MethodNotAllowed,
    /// A query, a path or a JSON value is wrong.
    Invalid(Invalid),
    /// The request is not authenticated.
    Refused(Refused),
    /// The token may not delete.
    Forbidden(Forbidden),
    /// The `size` of an add is over the body limit.
    TooLarge,
    /// The body of an add is longer than its `size`.
    BodyLongerThanSize,
    /// The memory the add needs was not given.
    Memory(BudgetRefused),
    /// The request, or the verify, ran out of time.
    Timeout,
    /// What an add did.
    Added(Result<Added, AddError>),
    /// What a get found. The media type of bytes is the one of the add that
    /// `Fetched::Bytes` carries.
    Got {
        /// The document asked for.
        id: DocumentId,
        /// What `Library::get` answered.
        fetched: Result<Fetched, GetError>,
        /// How long the body of the response may take to be sent.
        send_limit: Duration,
    },
    /// The record of a document.
    Record(Result<Record, LocationError>),
    /// The documents of a space.
    Listed(Result<Vec<DocumentId>, LocationError>),
    /// What a link or an unlink did.
    Linked(Result<Record, LinkError>),
    /// What a remove did.
    Removed(Result<Removed, RemoveError>),
    /// What a verify found.
    Verified(Result<Report, VerifyError>),
}

/// The chain of an error and its sources, for the log.
fn chain(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    text
}

/// A body of JSON.
fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_vec(body) {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            *response.status_mut() = status;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            response
        }
        Err(error) => {
            tracing::error!(error = %error, "a response body could not be written");
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            response
        }
    }
}

/// The codes of an error answer: the one definition of each code's name, status,
/// sentence and whether the client may try again. The table in the module doc says
/// the same in prose; this is what the answers are made from.
#[derive(Clone, Copy, Debug)]
enum Code {
    Invalid,
    Unauthorized,
    Forbidden,
    TooLarge,
    SizeMismatch,
    DigestMismatch,
    DerivedFromItself,
    Corrupt,
    NotStored,
    ReadBackMismatch,
    StoreDenied,
    Unavailable,
    Busy,
    Timeout,
    Internal,
    NotFound,
    MethodNotAllowed,
}

impl Code {
    /// The name of the code, as a client reads it in `code`.
    fn code(self) -> &'static str {
        match self {
            Self::Invalid => "invalid",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::TooLarge => "too_large",
            Self::SizeMismatch => "size_mismatch",
            Self::DigestMismatch => "digest_mismatch",
            Self::DerivedFromItself => "derived_from_itself",
            Self::Corrupt => "corrupt",
            Self::NotStored => "not_stored",
            Self::ReadBackMismatch => "read_back_mismatch",
            Self::StoreDenied => "store_denied",
            Self::Unavailable => "unavailable",
            Self::Busy => "busy",
            Self::Timeout => "timeout",
            Self::Internal => "internal",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
        }
    }

    fn status(self) -> StatusCode {
        match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::SizeMismatch | Self::DigestMismatch | Self::DerivedFromItself => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            Self::Corrupt | Self::NotStored => StatusCode::CONFLICT,
            Self::ReadBackMismatch | Self::StoreDenied => StatusCode::BAD_GATEWAY,
            Self::Unavailable | Self::Busy | Self::Timeout => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
        }
    }

    /// The sentence for a person, which names no place and no credential. Some codes
    /// are told with a sentence of their own ([`failure_saying`]); this is the one
    /// they have when they are not.
    fn message(self) -> &'static str {
        match self {
            Self::Invalid => "the request is not valid",
            Self::Unauthorized => "the request is not authenticated",
            Self::Forbidden => Forbidden::MESSAGE,
            Self::TooLarge => "the document is larger than this server takes",
            Self::SizeMismatch => "the body is longer than the size given",
            Self::DigestMismatch => "the bytes do not hash to the id given",
            Self::DerivedFromItself => "a document cannot be derived from itself",
            Self::Corrupt => {
                "the bytes stored under the id do not hash to it; a verify that sets aside moves them out of the way"
            }
            Self::NotStored => "the document is not stored; add its bytes first",
            Self::ReadBackMismatch => {
                "the bytes read back from the storage are not intact; try the add again"
            }
            Self::StoreDenied => "the storage refused the call",
            Self::Unavailable => "the storage is unavailable; try again",
            Self::Busy => "the server is holding as much as it may; try again",
            Self::Timeout => "the request took too long; the storage may be slow",
            Self::Internal => "the server failed",
            Self::NotFound => "there is no such path",
            Self::MethodNotAllowed => "the path does not take this method",
        }
    }

    /// Whether the same request may succeed later.
    fn retry_later(self) -> bool {
        matches!(self, Self::Unavailable | Self::Busy | Self::Timeout)
    }
}

/// An error answer with the sentence of its code.
fn failure(code: Code) -> Response {
    failure_saying(code, code.message())
}

/// An error answer with a sentence of its own, for the codes whose sentence says which
/// value was wrong (and never what the value was).
fn failure_saying(code: Code, message: &str) -> Response {
    let mut response = json(code.status(), &from_domain::error(code.code(), message));
    let headers = response.headers_mut();
    if code.retry_later() {
        headers.insert(
            header::RETRY_AFTER,
            HeaderValue::from_static(RETRY_AFTER_SECS),
        );
    }
    if matches!(code, Code::Unauthorized) {
        headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}

fn internal(error: &(dyn Error + 'static)) -> Response {
    tracing::error!(error = %chain(error), "the server failed");
    failure(Code::Internal)
}

/// What a failure of a place is, by its kind.
fn location(error: &LocationError) -> Response {
    tracing::warn!(kind = %error.kind(), source = %chain(error), "a place failed");
    failure(match error.kind() {
        LocationErrorKind::Unavailable => Code::Unavailable,
        LocationErrorKind::Denied => Code::StoreDenied,
        LocationErrorKind::Other => Code::Internal,
    })
}

fn added(result: Result<Added, AddError>) -> Response {
    match result {
        Ok(done) => {
            let (status, id) = match done.bytes() {
                BytesWrite::Written => (StatusCode::CREATED, Some(done.record().document())),
                BytesWrite::AlreadyIntact => (StatusCode::OK, None),
            };
            let mut response = json(status, &from_domain::added(&done));
            if let Some(id) = id
                && let Ok(place) = HeaderValue::from_str(&format!("/v1/documents/{id}"))
            {
                response.headers_mut().insert(header::LOCATION, place);
            }
            response
        }
        Err(error) => match &error {
            AddError::DigestMismatch { .. } => {
                failure_saying(Code::DigestMismatch, &error.to_string())
            }
            AddError::SizeMismatch { .. } => failure_saying(Code::SizeMismatch, &error.to_string()),
            AddError::Entry(EntryError::DerivedFromSelf) => {
                failure_saying(Code::DerivedFromItself, &error.to_string())
            }
            AddError::CorruptInLocation { .. } => failure(Code::Corrupt),
            AddError::ReadBackMismatch { .. } => failure(Code::ReadBackMismatch),
            AddError::Time(inner) => internal(inner),
            AddError::Digest(inner) => internal(inner),
            AddError::Location(inner) => location(inner),
        },
    }
}

/// The media type an add states for the bytes, as a header value.
fn media_type_of(added: &Recorded<Addition>) -> HeaderValue {
    HeaderValue::from_str(added.value().media_type().as_str())
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
}

fn got(id: &DocumentId, fetched: Result<Fetched, GetError>, send_limit: Duration) -> Response {
    match fetched {
        Ok(Fetched::Bytes { bytes, added }) => {
            // The body is sent in chunks under a time limit, and the memory the bytes
            // count goes back when it is sent or when the limit is over.
            let mut response = Response::new(Body::new(Bounded::new(bytes, send_limit)));
            let headers = response.headers_mut();
            headers.insert(header::CONTENT_TYPE, media_type_of(&added));
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            if let Ok(etag) = HeaderValue::from_str(&format!("\"{id}\"")) {
                headers.insert(header::ETAG, etag);
            }
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, immutable"),
            );
            response
        }
        Ok(found @ Fetched::NotStored(_)) => {
            let status = match &found {
                Fetched::NotStored(Content::Removed(_)) => StatusCode::GONE,
                Fetched::NotStored(Content::Stored(_)) => {
                    return internal(&StoredIsNotUnstored);
                }
                Fetched::NotStored(Content::Absent | Content::SetAside(_))
                | Fetched::Bytes { .. }
                | Fetched::Missing(_)
                | Fetched::Corrupt(_) => StatusCode::NOT_FOUND,
            };
            json(status, &fetched_dto(&found))
        }
        Ok(found @ (Fetched::Missing(_) | Fetched::Corrupt(_))) => {
            json(StatusCode::INTERNAL_SERVER_ERROR, &fetched_dto(&found))
        }
        Err(GetError::Digest(inner)) => internal(&inner),
        Err(GetError::Location(inner)) => location(&inner),
    }
}

fn fetched_dto(found: &Fetched) -> FetchedDto {
    from_domain::fetched(found)
}

/// `Library::get` never answers `NotStored` with a content that is stored; if it
/// did, it would be a fault of the server.
#[derive(Debug, thiserror::Error)]
#[error("a get answered `not stored` for a document whose record says it is stored")]
struct StoredIsNotUnstored;

fn linked(result: Result<Record, LinkError>) -> Response {
    match result {
        Ok(record) => json(StatusCode::OK, &from_domain::record(&record)),
        Err(error) => match &error {
            LinkError::NotStored { .. } => failure(Code::NotStored),
            LinkError::Entry(inner) => internal(inner),
            LinkError::Time(inner) => internal(inner),
            LinkError::Location(inner) => location(inner),
        },
    }
}

fn removed(result: Result<Removed, RemoveError>) -> Response {
    match result {
        Ok(done) => json(StatusCode::OK, &from_domain::removed(&done)),
        Err(error) => match &error {
            RemoveError::Corrupt { .. } => failure(Code::Corrupt),
            RemoveError::Entry(inner) => internal(inner),
            RemoveError::Time(inner) => internal(inner),
            RemoveError::Digest(inner) => internal(inner),
            RemoveError::Location(inner) => location(inner),
        },
    }
}

/// What an outcome is in HTTP. See the table in the module doc.
///
/// # Panics
///
/// For a get that found bytes, outside a tokio runtime: its body is a [`Bounded`],
/// whose timer is a task.
#[must_use]
pub fn respond(outcome: Outcome) -> Reply {
    Reply(match outcome {
        Outcome::Healthy => {
            let mut response = Response::new(Body::from("ok"));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            response
        }
        Outcome::NotFound => failure(Code::NotFound),
        Outcome::MethodNotAllowed => failure(Code::MethodNotAllowed),
        Outcome::Invalid(Invalid(message)) => failure_saying(Code::Invalid, &message),
        Outcome::Refused(_) => failure(Code::Unauthorized),
        Outcome::Forbidden(Forbidden) => failure(Code::Forbidden),
        Outcome::TooLarge | Outcome::Memory(BudgetRefused::TooLarge) => failure(Code::TooLarge),
        Outcome::BodyLongerThanSize => failure(Code::SizeMismatch),
        Outcome::Memory(BudgetRefused::Busy) => failure(Code::Busy),
        Outcome::Timeout => failure(Code::Timeout),
        Outcome::Added(result) => added(result),
        Outcome::Got {
            id,
            fetched,
            send_limit,
        } => got(&id, fetched, send_limit),
        Outcome::Record(Ok(record)) => json(StatusCode::OK, &from_domain::record(&record)),
        Outcome::Record(Err(error)) => location(&error),
        Outcome::Listed(Ok(documents)) => json(StatusCode::OK, &from_domain::list(&documents)),
        Outcome::Listed(Err(error)) => location(&error),
        Outcome::Linked(result) => linked(result),
        Outcome::Removed(result) => removed(result),
        Outcome::Verified(Ok(report)) => json(StatusCode::OK, &from_domain::report(&report)),
        Outcome::Verified(Err(VerifyError::Location(error))) => location(&error),
    })
}

/// A path that no route has.
pub async fn not_found() -> Reply {
    respond(Outcome::NotFound)
}

/// A method that the route does not take.
pub async fn method_not_allowed() -> Reply {
    respond(Outcome::MethodNotAllowed)
}

/// Ends a request that has run longer than `limit` with the answer of
/// [`Outcome::Timeout`]: the same status, 503, that `tower_http`'s
/// `TimeoutLayer::with_status_code` would give, with the body and `Retry-After`
/// that every other 503 has. The work of the request is dropped where it stands,
/// which is a stop midway of the contract of the place (G3).
pub async fn deadline(State(limit): State<Duration>, request: Request, next: Next) -> Response {
    match tokio::time::timeout(limit, next.run(request)).await {
        Ok(response) => response,
        Err(_elapsed) => respond(Outcome::Timeout).into_response(),
    }
}
