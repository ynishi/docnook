//! The query strings of the HTTP surface, read into the values of `docnook-core`.
//!
//! What a query string means is a matter of the URL, so it is read here and not in
//! `docnook_core::api` (which reads JSON only): the text is percent-decoded, each
//! name is checked against the names the path takes, and each value is given to the
//! constructor of the value it stands for (`MediaType::new`, `Uri::new`, and the
//! others), so that what comes out meets the rules of its type.
//!
//! | path | parameters |
//! |---|---|
//! | `POST /v1/documents/{id}` | `size` (required, whole bytes), `media_type` (else the `Content-Type` of the request), `file_name`, `origin` |
//! | `DELETE /v1/documents/{id}` | `reason` (required) |
//! | `DELETE /v1/documents/{id}/links` | `uri` (required) |
//!
//! `origin` is the name of a kind of origin, as `docnook_core::api::OriginKindDto`
//! names them (the default is the first, `by_hand`): `fetched` takes `url`, and
//! `retrieved_at` in milliseconds since the Unix epoch, and `derived` takes `from`, an
//! id, and `tool` and `version`. A parameter that the path, or the chosen origin, does not take is an
//! error, and so is one that is given twice: the request says what it means, or it is
//! not answered.
//!
//! # Errors
//!
//! A [`QueryError`] names the parameter and the rule; it never repeats the value.

use std::collections::BTreeMap;

use docnook_core::api::{OriginKindDto, parse};
use docnook_core::domain::{
    ByteSize, DocumentId, FetchedUrl, FileName, MediaType, Origin, Reason, Timestamp, Tool, Uri,
};
use thiserror::Error;

/// A query string that does not say what a path takes.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum QueryError {
    /// A parameter that this path does not take (or, for an origin, that the chosen
    /// origin does not take).
    #[error("the query has a parameter that this request does not take")]
    NotTaken,
    /// A parameter that is given more than once.
    #[error("the parameter `{name}` is given more than once")]
    Repeated {
        /// The parameter.
        name: &'static str,
    },
    /// A parameter that is needed and not given.
    #[error("the parameter `{name}` is needed")]
    Missing {
        /// The parameter.
        name: &'static str,
    },
    /// A value that breaks the rule of what it stands for.
    #[error("the parameter `{name}` is not valid: {why}")]
    Bad {
        /// The parameter.
        name: &'static str,
        /// The rule, as the type that refused it says it.
        why: String,
    },
}

/// The parameters of a query, decoded, each name at most once.
struct Params {
    values: BTreeMap<&'static str, String>,
}

impl Params {
    /// Decodes `raw`, taking only the names in `allowed`.
    fn read(raw: Option<&str>, allowed: &[&'static str]) -> Result<Self, QueryError> {
        let mut values = BTreeMap::new();
        for (name, value) in form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
            let Some(&name) = allowed.iter().find(|&&known| known == name) else {
                return Err(QueryError::NotTaken);
            };
            if values.insert(name, value.into_owned()).is_some() {
                return Err(QueryError::Repeated { name });
            }
        }
        Ok(Self { values })
    }

    fn take(&mut self, name: &'static str) -> Option<String> {
        self.values.remove(name)
    }

    fn need(&mut self, name: &'static str) -> Result<String, QueryError> {
        self.take(name).ok_or(QueryError::Missing { name })
    }

    /// Every parameter has been taken.
    fn done(self) -> Result<(), QueryError> {
        if self.values.is_empty() {
            Ok(())
        } else {
            Err(QueryError::NotTaken)
        }
    }
}

fn bad(name: &'static str, why: &dyn std::fmt::Display) -> QueryError {
    QueryError::Bad {
        name,
        why: why.to_string(),
    }
}

/// What the query of an add says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddQuery {
    /// The size the client says the bytes are.
    pub size: ByteSize,
    /// The media type: the parameter, or else the `Content-Type` without parameters.
    pub media_type: MediaType,
    /// The file name the bytes had, if one was given.
    pub file_name: Option<FileName>,
    /// Where the document came from.
    pub origin: Origin,
}

/// Reads the query of an add; `content_type` is the header of the request.
///
/// # Errors
///
/// [`QueryError`] for a parameter that is not taken, given twice, missing or not
/// valid.
pub fn add(raw: Option<&str>, content_type: Option<&str>) -> Result<AddQuery, QueryError> {
    let mut params = Params::read(
        raw,
        &[
            "size",
            "media_type",
            "file_name",
            "origin",
            "url",
            "retrieved_at",
            "from",
            "tool",
            "version",
        ],
    )?;
    let size = params.need("size")?;
    let size = size
        .parse::<u64>()
        .map_err(|_| bad("size", &"not a whole number of bytes"))?;
    let media_type = match params.take("media_type") {
        Some(text) => text,
        None => content_type
            .and_then(|header| header.split(';').next())
            .map(|text| text.trim().to_owned())
            .ok_or(QueryError::Missing { name: "media_type" })?,
    };
    let media_type = MediaType::new(&media_type).map_err(|why| bad("media_type", &why))?;
    let file_name = params
        .take("file_name")
        .map(|text| FileName::new(&text))
        .transpose()
        .map_err(|why| bad("file_name", &why))?;
    // The names of the kinds are those of `OriginDto`, which `docnook_core::api` defines
    // once (`OriginKindDto`).
    let kind = match params.take("origin") {
        None => OriginKindDto::ByHand,
        Some(name) => name.parse::<OriginKindDto>().map_err(|_| {
            bad(
                "origin",
                &format!("not one of {}", OriginKindDto::choices()),
            )
        })?,
    };
    let origin = match kind {
        OriginKindDto::ByHand => Origin::ByHand,
        OriginKindDto::Fetched => {
            let url = params.need("url")?;
            let at = params.need("retrieved_at")?;
            Origin::Fetched {
                url: FetchedUrl::new(&url).map_err(|why| bad("url", &why))?,
                retrieved_at: Timestamp::from_unix_millis(
                    at.parse::<i64>()
                        .map_err(|_| bad("retrieved_at", &"not a whole number of milliseconds"))?,
                ),
            }
        }
        OriginKindDto::Derived => {
            let from = params.need("from")?;
            let tool = params.need("tool")?;
            let version = params.need("version")?;
            Origin::Derived {
                from: document_id("from", &from)?,
                tool: Tool::new(&tool, &version).map_err(|why| bad("tool", &why))?,
            }
        }
    };
    params.done()?;
    Ok(AddQuery {
        size: ByteSize::new(size),
        media_type,
        file_name,
        origin,
    })
}

fn document_id(name: &'static str, text: &str) -> Result<DocumentId, QueryError> {
    parse::document_id(text).map_err(|why| bad(name, &why))
}

/// Reads the query of a remove: the reason.
///
/// # Errors
///
/// [`QueryError`] for a parameter that is not taken, given twice, missing or not
/// valid.
pub fn remove(raw: Option<&str>) -> Result<Reason, QueryError> {
    let mut params = Params::read(raw, &["reason"])?;
    let reason = params.need("reason")?;
    params.done()?;
    Reason::new(&reason).map_err(|why| bad("reason", &why))
}

/// Reads the query of an unlink: the link.
///
/// # Errors
///
/// [`QueryError`] for a parameter that is not taken, given twice, missing or not
/// valid.
pub fn unlink(raw: Option<&str>) -> Result<Uri, QueryError> {
    let mut params = Params::read(raw, &["uri"])?;
    let uri = params.need("uri")?;
    params.done()?;
    Uri::new(&uri).map_err(|why| bad("uri", &why))
}
