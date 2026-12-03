//! What the server's answer is: [`reply`] and [`reply_bytes`] turn a status, the headers
//! that matter and a body into the result or a [`Failure`]. Nothing here does I/O, so the
//! whole table of the server's answers is tested as values.

use std::time::Duration;

use docnook_core::api::{ContentDto, ErrorCodeDto, ErrorDto, FetchedDto, parse};
use docnook_core::app::Start;
use docnook_core::domain::{DocumentId, MediaType};
use serde::de::DeserializeOwned;

use super::failure::{ConflictKind, DecodeError, Failure};
use super::retrieve::Document;

/// The headers of an answer that are read: the rest of them say nothing this client uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    /// `Content-Type`.
    pub content_type: Option<String>,
    /// `Retry-After`.
    pub retry_after: Option<String>,
}

/// Whether a status is a success. 200 and 201 are the successes of the server's table;
/// anything else is read as a failure, and what the table does not have comes out as
/// [`Failure::Unknown`] or [`Failure::Redirected`].
pub(crate) fn succeeded(status: u16) -> bool {
    matches!(status, 200 | 201)
}

/// The result of a call whose answer is a JSON shape, or why it is not.
///
/// The code of an error answer is read by [`ErrorCodeDto`], the kind of the answer of a get
/// by [`FetchedDto`]; the status is not asked to tell two answers apart. The table of
/// which code has which status is the server's alone, and this function keeps no copy: a code
/// that goes with another status than the server's table says is still the code.
///
/// # Errors
///
/// [`Failure`]: see its variants for what each answer is.
pub fn reply<T: DeserializeOwned>(
    status: u16,
    headers: &Headers,
    body: &[u8],
) -> Result<T, Failure> {
    if succeeded(status) {
        serde_json::from_slice(body).map_err(|source| {
            Failure::Decode(DecodeError::caused_by(
                "the body of the answer is not the shape that was expected",
                source,
            ))
        })
    } else {
        Err(failure(status, headers, body))
    }
}

/// The document an answer names, such as the one a page of summaries says the next page
/// starts after. A text that is not an id is an answer that is not in the shape this client
/// reads ([`Failure::Decode`]), and is not read as a document.
///
/// # Errors
///
/// [`Failure::Decode`] when the text is not an id.
pub fn named_document(text: &str) -> Result<DocumentId, Failure> {
    parse::document_id(text).map_err(|source| {
        Failure::Decode(DecodeError::caused_by(
            "the answer names a document that is not an id",
            source,
        ))
    })
}

/// Where the page after one read from `start` starts, when the answer says it starts after
/// the document `text` names. The documents are in the order of their ids, so that id is
/// greater than the one the page started after: an answer that names it or one before it
/// would have a walk through the pages read the same pages again without end, and is an
/// answer this client does not read ([`Failure::Decode`]).
///
/// # Errors
///
/// [`Failure::Decode`] when the text is not an id, or names an id that is not after `start`.
pub fn next_start(start: &Start, text: &str) -> Result<Start, Failure> {
    let after = named_document(text)?;
    match start {
        Start::After(before) if after <= *before => Err(Failure::Decode(DecodeError::new(
            "the answer says the next page starts where this one did, or before",
        ))),
        Start::First | Start::After(_) => Ok(Start::After(after)),
    }
}

/// The bytes of a get, with their media type, or why there are none: [`reply`] for the
/// answer of `GET /v1/documents/{id}`, whose success has the bytes as its body.
///
/// # Errors
///
/// [`Failure`], as for [`reply`]; a success without a usable `Content-Type` is
/// [`Failure::Decode`].
pub fn reply_bytes(status: u16, headers: &Headers, body: Vec<u8>) -> Result<Document, Failure> {
    if succeeded(status) {
        Ok(Document {
            media_type: media_type_of(headers).map_err(Failure::Decode)?,
            bytes: body,
        })
    } else {
        Err(failure(status, headers, &body))
    }
}

/// The media type the `Content-Type` of an answer says, without its parameters.
pub(crate) fn media_type_of(headers: &Headers) -> Result<MediaType, DecodeError> {
    let Some(text) = headers.content_type.as_deref() else {
        return Err(DecodeError::new("the answer has no Content-Type"));
    };
    let head = text.split_once(';').map_or(text, |(head, _)| head);
    MediaType::new(head.trim())
        .map_err(|source| DecodeError::caused_by("the Content-Type is not a media type", source))
}

/// What an answer that is not a success is: a redirect, or an `ErrorDto`, told by its code,
/// or the body of a get, told by its kind. The two shapes have no field in common that
/// decides, so one is tried and then the other; a body that is neither is an answer this
/// client does not know.
pub(crate) fn failure(status: u16, headers: &Headers, body: &[u8]) -> Failure {
    if (300..=399).contains(&status) {
        return Failure::Redirected;
    }
    if let Ok(error) = serde_json::from_slice::<ErrorDto>(body) {
        return from_error(status, headers, error);
    }
    if let Ok(fetched) = serde_json::from_slice::<FetchedDto>(body) {
        return from_fetched(status, fetched);
    }
    Failure::Unknown {
        status,
        error: ErrorDto {
            code: String::new(),
            message: format!(
                "the body of the answer ({} bytes) is not an error of the server",
                body.len()
            ),
        },
    }
}

/// What a code is. Every code is listed, so a code that is added stops this from compiling
/// until it is decided here.
fn from_error(status: u16, headers: &Headers, error: ErrorDto) -> Failure {
    let Ok(code) = error.code.parse::<ErrorCodeDto>() else {
        return Failure::Unknown { status, error };
    };
    let message = error.message;
    match code {
        ErrorCodeDto::Unauthorized => Failure::Unauthorized,
        ErrorCodeDto::Forbidden => Failure::Forbidden,
        ErrorCodeDto::Invalid | ErrorCodeDto::DerivedFromItself => {
            Failure::Rejected { code, message }
        }
        ErrorCodeDto::SizeMismatch | ErrorCodeDto::DigestMismatch => {
            Failure::Mismatch { code, message }
        }
        ErrorCodeDto::TooLarge => Failure::TooLarge,
        ErrorCodeDto::NotFound | ErrorCodeDto::MethodNotAllowed => Failure::NoRoute { code },
        ErrorCodeDto::Corrupt => Failure::Conflict {
            kind: ConflictKind::Corrupt,
            message,
        },
        ErrorCodeDto::NotStored => Failure::Conflict {
            kind: ConflictKind::NotStored,
            message,
        },
        ErrorCodeDto::StoreDenied => Failure::StoreDenied,
        ErrorCodeDto::ReadBackMismatch => Failure::ReadBack,
        ErrorCodeDto::Internal => Failure::Internal,
        ErrorCodeDto::Unavailable | ErrorCodeDto::Busy | ErrorCodeDto::Timeout => {
            Failure::Unavailable {
                code,
                retry_after: retry_after(headers),
            }
        }
    }
}

/// What the body of a failed get says: a removed document is told from one that is not
/// stored by the content in the body, and a get that found bytes does not fail.
fn from_fetched(status: u16, fetched: FetchedDto) -> Failure {
    match fetched {
        FetchedDto::NotStored { content } => match content {
            ContentDto::Removed(removal) => Failure::Removed(Box::new(FetchedDto::NotStored {
                content: ContentDto::Removed(removal),
            })),
            other @ (ContentDto::Absent | ContentDto::Stored(_) | ContentDto::SetAside(_)) => {
                Failure::NotStored(Box::new(FetchedDto::NotStored { content: other }))
            }
        },
        FetchedDto::Missing { added } => Failure::Damaged(Box::new(FetchedDto::Missing { added })),
        FetchedDto::Corrupt { added } => Failure::Damaged(Box::new(FetchedDto::Corrupt { added })),
        FetchedDto::Bytes { .. } => Failure::Unknown {
            status,
            error: ErrorDto {
                code: String::new(),
                message: "an error answer that says it has bytes".to_owned(),
            },
        },
    }
}

/// The seconds `Retry-After` says. A date, which the header may also be, is not read.
fn retry_after(headers: &Headers) -> Option<Duration> {
    let text = headers.retry_after.as_deref()?;
    match text.trim().parse::<u64>() {
        Ok(seconds) => Some(Duration::from_secs(seconds)),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use docnook_core::api::{AdditionDto, ListDto, RecordedDto, RemovalDto};

    use super::*;

    fn headers() -> Headers {
        Headers::default()
    }

    fn error_body(code: &str) -> Vec<u8> {
        format!(r#"{{"code":"{code}","message":"a sentence"}}"#).into_bytes()
    }

    fn stated() -> RecordedDto<AdditionDto> {
        RecordedDto {
            at: 1,
            actor: "someone".to_owned(),
            value: AdditionDto {
                size: 3,
                media_type: "text/plain".to_owned(),
                file_name: None,
            },
        }
    }

    fn fetched_body(fetched: &FetchedDto) -> Vec<u8> {
        serde_json::to_vec(fetched).expect("serialises")
    }

    /// Every row of the server's table of statuses: the status, the body and what a client
    /// makes of it.
    #[test]
    fn every_answer_of_the_servers_table() {
        type Check = fn(&Failure) -> bool;
        let removed = FetchedDto::NotStored {
            content: ContentDto::Removed(RemovalDto {
                removal: RecordedDto {
                    at: 2,
                    actor: "someone".to_owned(),
                    value: "not needed".to_owned(),
                },
                was: None,
            }),
        };
        let absent = FetchedDto::NotStored {
            content: ContentDto::Absent,
        };
        let set_aside_note = FetchedDto::NotStored {
            content: ContentDto::SetAside(docnook_core::api::SetAsideNoteDto {
                set_aside: RecordedDto {
                    at: 2,
                    actor: "someone".to_owned(),
                    value: "sha256:".to_owned() + &"0".repeat(64),
                },
                was: None,
            }),
        };
        let missing = FetchedDto::Missing { added: stated() };
        let corrupt = FetchedDto::Corrupt { added: stated() };
        let table: Vec<(&str, u16, Vec<u8>, Check)> = vec![
            ("400 invalid", 400, error_body("invalid"), |f| {
                matches!(
                    f,
                    Failure::Rejected {
                        code: ErrorCodeDto::Invalid,
                        ..
                    }
                )
            }),
            ("401 unauthorized", 401, error_body("unauthorized"), |f| {
                matches!(f, Failure::Unauthorized)
            }),
            ("403 forbidden", 403, error_body("forbidden"), |f| {
                matches!(f, Failure::Forbidden)
            }),
            ("413 too_large", 413, error_body("too_large"), |f| {
                matches!(f, Failure::TooLarge)
            }),
            ("422 size_mismatch", 422, error_body("size_mismatch"), |f| {
                matches!(
                    f,
                    Failure::Mismatch {
                        code: ErrorCodeDto::SizeMismatch,
                        ..
                    }
                )
            }),
            (
                "422 digest_mismatch",
                422,
                error_body("digest_mismatch"),
                |f| {
                    matches!(
                        f,
                        Failure::Mismatch {
                            code: ErrorCodeDto::DigestMismatch,
                            ..
                        }
                    )
                },
            ),
            (
                "422 derived_from_itself",
                422,
                error_body("derived_from_itself"),
                |f| {
                    matches!(
                        f,
                        Failure::Rejected {
                            code: ErrorCodeDto::DerivedFromItself,
                            ..
                        }
                    )
                },
            ),
            ("409 corrupt", 409, error_body("corrupt"), |f| {
                matches!(
                    f,
                    Failure::Conflict {
                        kind: ConflictKind::Corrupt,
                        ..
                    }
                )
            }),
            ("409 not_stored", 409, error_body("not_stored"), |f| {
                matches!(
                    f,
                    Failure::Conflict {
                        kind: ConflictKind::NotStored,
                        ..
                    }
                )
            }),
            ("404 get, never added", 404, fetched_body(&absent), |f| {
                matches!(f, Failure::NotStored(_))
            }),
            (
                "404 get, set aside",
                404,
                fetched_body(&set_aside_note),
                |f| matches!(f, Failure::NotStored(_)),
            ),
            ("410 get, removed", 410, fetched_body(&removed), |f| {
                matches!(f, Failure::Removed(_))
            }),
            (
                "500 get, missing",
                500,
                fetched_body(&missing),
                |f| matches!(f, Failure::Damaged(found) if matches!(**found, FetchedDto::Missing { .. })),
            ),
            (
                "500 get, corrupt",
                500,
                fetched_body(&corrupt),
                |f| matches!(f, Failure::Damaged(found) if matches!(**found, FetchedDto::Corrupt { .. })),
            ),
            (
                "502 read_back_mismatch",
                502,
                error_body("read_back_mismatch"),
                |f| matches!(f, Failure::ReadBack),
            ),
            ("502 store_denied", 502, error_body("store_denied"), |f| {
                matches!(f, Failure::StoreDenied)
            }),
            ("503 unavailable", 503, error_body("unavailable"), |f| {
                matches!(
                    f,
                    Failure::Unavailable {
                        code: ErrorCodeDto::Unavailable,
                        ..
                    }
                )
            }),
            ("503 busy", 503, error_body("busy"), |f| {
                matches!(
                    f,
                    Failure::Unavailable {
                        code: ErrorCodeDto::Busy,
                        ..
                    }
                )
            }),
            ("503 timeout", 503, error_body("timeout"), |f| {
                matches!(
                    f,
                    Failure::Unavailable {
                        code: ErrorCodeDto::Timeout,
                        ..
                    }
                )
            }),
            ("500 internal", 500, error_body("internal"), |f| {
                matches!(f, Failure::Internal)
            }),
            ("404 not_found", 404, error_body("not_found"), |f| {
                matches!(
                    f,
                    Failure::NoRoute {
                        code: ErrorCodeDto::NotFound
                    }
                )
            }),
            (
                "405 method_not_allowed",
                405,
                error_body("method_not_allowed"),
                |f| {
                    matches!(
                        f,
                        Failure::NoRoute {
                            code: ErrorCodeDto::MethodNotAllowed
                        }
                    )
                },
            ),
            (
                "500 a code of a later version",
                500,
                error_body("from_the_future"),
                |f| matches!(f, Failure::Unknown { status: 500, error } if error.code == "from_the_future"),
            ),
            (
                "503 a code of a later version",
                503,
                error_body("from_the_future"),
                |f| matches!(f, Failure::Unknown { status: 503, .. }),
            ),
            (
                "502 a proxy's page",
                502,
                b"<html>Bad Gateway</html>".to_vec(),
                |f| matches!(f, Failure::Unknown { status: 502, error } if error.code.is_empty()),
            ),
            ("an error with no body", 500, Vec::new(), |f| {
                matches!(f, Failure::Unknown { status: 500, .. })
            }),
            (
                "a status the table does not have",
                418,
                error_body("invalid"),
                |f| {
                    // The status is not asked: the code says what it is.
                    matches!(
                        f,
                        Failure::Rejected {
                            code: ErrorCodeDto::Invalid,
                            ..
                        }
                    )
                },
            ),
            ("302 a redirect", 302, Vec::new(), |f| {
                matches!(f, Failure::Redirected)
            }),
        ];
        for (name, status, body, check) in table {
            let failure = reply::<ListDto>(status, &headers(), &body).expect_err(name);
            assert!(check(&failure), "{name}: {failure:?}");
            let failure = reply_bytes(status, &headers(), body).expect_err(name);
            assert!(check(&failure), "{name} (a get): {failure:?}");
        }
    }

    #[test]
    fn every_code_has_an_answer() {
        // A code the server writes is never `Unknown` to this client.
        for code in ErrorCodeDto::ALL {
            let failure = reply::<ListDto>(500, &headers(), &error_body(code.as_str()))
                .expect_err(code.as_str());
            assert!(
                !matches!(failure, Failure::Unknown { .. }),
                "{code}: {failure:?}"
            );
        }
    }

    #[test]
    fn a_success_is_read_as_its_shape() {
        let list: ListDto = reply(200, &headers(), br#"{"documents":["a","b"]}"#).expect("a list");
        assert_eq!(list.documents, ["a", "b"]);
        let list: ListDto = reply(201, &headers(), br#"{"documents":[]}"#).expect("a list");
        assert!(list.documents.is_empty());
        assert!(matches!(
            reply::<ListDto>(200, &headers(), b"not json"),
            Err(Failure::Decode(_))
        ));
        assert!(matches!(
            reply::<ListDto>(200, &headers(), br#"{"other":1}"#),
            Err(Failure::Decode(_))
        ));
    }

    #[test]
    fn a_get_has_its_media_type_from_the_content_type() {
        let with = |value: Option<&str>| Headers {
            content_type: value.map(str::to_owned),
            retry_after: None,
        };
        let document = reply_bytes(200, &with(Some("text/plain")), b"abc".to_vec()).expect("bytes");
        assert_eq!(document.media_type.as_str(), "text/plain");
        assert_eq!(document.bytes, b"abc");
        // A later version may add parameters; they are not part of the media type.
        let document =
            reply_bytes(200, &with(Some("Text/Plain; charset=utf-8")), Vec::new()).expect("bytes");
        assert_eq!(document.media_type.as_str(), "text/plain");
        for bad in [None, Some(""), Some("plain"), Some("a b/c")] {
            assert!(
                matches!(
                    reply_bytes(200, &with(bad), b"abc".to_vec()),
                    Err(Failure::Decode(_))
                ),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn retry_after_is_the_seconds_the_server_says() {
        let with = |value: &str| Headers {
            content_type: None,
            retry_after: Some(value.to_owned()),
        };
        let wait = |value: &str| match reply::<ListDto>(503, &with(value), &error_body("busy")) {
            Err(Failure::Unavailable { retry_after, .. }) => retry_after,
            other => panic!("not unavailable: {other:?}"),
        };
        assert_eq!(wait("5"), Some(Duration::from_secs(5)));
        assert_eq!(wait(" 12 "), Some(Duration::from_secs(12)));
        assert_eq!(wait("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(wait(""), None);
        match reply::<ListDto>(503, &headers(), &error_body("busy")) {
            Err(Failure::Unavailable { retry_after, .. }) => assert_eq!(retry_after, None),
            other => panic!("not unavailable: {other:?}"),
        }
    }

    #[test]
    fn the_next_page_starts_after_the_one_before() {
        let id = |digit: &str| format!("sha256:{}", digit.repeat(64));
        let after = |text: &str| Start::After(named_document(text).expect("an id"));
        assert_eq!(
            next_start(&Start::First, &id("1")).expect("a start"),
            after(&id("1"))
        );
        assert_eq!(
            next_start(&after(&id("1")), &id("2")).expect("a start"),
            after(&id("2"))
        );
        // The same id, or one before it, would read the same pages again.
        for text in [id("2"), id("1")] {
            assert!(matches!(
                next_start(&after(&id("2")), &text),
                Err(Failure::Decode(_))
            ));
        }
        assert!(matches!(
            next_start(&Start::First, "not an id"),
            Err(Failure::Decode(_))
        ));
    }
}
