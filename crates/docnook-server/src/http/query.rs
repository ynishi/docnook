//! The query strings of the HTTP surface, read into the values of `docnook-core`.
//!
//! What a query string means is a matter of the URL, so it is read here: the text is
//! percent-decoded, and the names the path takes, which parameters it needs and what the
//! number and the kind of origin are, are the shapes of `docnook_core::api::query`
//! (`AddQueryDto`, `RemoveQueryDto`, `UnlinkQueryDto`, `SummariesQueryDto`), which the client makes the query
//! from, so the names are written once. What this module adds is that each value is given to
//! the constructor of the value it stands for (`MediaType::new`, `Uri::new`, and the
//! others), so that what comes out meets the rules of its type.
//!
//! | path | parameters |
//! |---|---|
//! | `POST /v1/documents/{id}` | `size` (required, whole bytes), `media_type` (else the `Content-Type` of the request), `file_name`, `origin` |
//! | `DELETE /v1/documents/{id}` | `reason` (required) |
//! | `DELETE /v1/documents/{id}/links` | `uri` (required) |
//! | `GET /v1/summaries` | `after` (an id; else the first page), `limit` (from 1 to `PageSize::MAX`; else `PageSize::DEFAULT`) |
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

use docnook_core::api::query::{AFTER, FILE_NAME, FROM, LIMIT, MEDIA_TYPE, REASON, TOOL, URI, URL};
use docnook_core::api::{
    AddQueryDto, OriginDto, QueryFault, RemoveQueryDto, SummariesQueryDto, UnlinkQueryDto, parse,
};
use docnook_core::app::{PageSize, Start};
use docnook_core::domain::{
    ByteSize, DocumentId, FetchedUrl, FileName, MediaType, Origin, Reason, Timestamp, Tool, Uri,
};

/// A query string that does not say what a path takes: the fault of `docnook_core::api`,
/// whose sentence names the parameter and the rule and never repeats the value.
pub type QueryError = QueryFault;

/// The pairs of a raw query, percent-decoded.
fn decoded(raw: Option<&str>) -> impl Iterator<Item = (String, String)> + '_ {
    form_urlencoded::parse(raw.unwrap_or_default().as_bytes())
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
}

fn bad(name: &'static str, why: &dyn std::fmt::Display) -> QueryError {
    QueryFault::Bad {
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
    let shape = AddQueryDto::from_pairs(decoded(raw))?;
    let media_type = match shape.media_type {
        Some(text) => text,
        None => content_type
            .and_then(|header| header.split(';').next())
            .map(|text| text.trim().to_owned())
            .ok_or(QueryFault::Missing { name: MEDIA_TYPE })?,
    };
    let media_type = MediaType::new(&media_type).map_err(|why| bad(MEDIA_TYPE, &why))?;
    let file_name = shape
        .file_name
        .map(|text| FileName::new(&text))
        .transpose()
        .map_err(|why| bad(FILE_NAME, &why))?;
    let origin = match shape.origin {
        OriginDto::ByHand => Origin::ByHand,
        OriginDto::Fetched { url, retrieved_at } => Origin::Fetched {
            url: FetchedUrl::new(&url).map_err(|why| bad(URL, &why))?,
            retrieved_at: Timestamp::from_unix_millis(retrieved_at),
        },
        OriginDto::Derived {
            from,
            tool,
            version,
        } => Origin::Derived {
            from: document_id(FROM, &from)?,
            tool: Tool::new(&tool, &version).map_err(|why| bad(TOOL, &why))?,
        },
    };
    Ok(AddQuery {
        size: ByteSize::new(shape.size),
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
    let shape = RemoveQueryDto::from_pairs(decoded(raw))?;
    Reason::new(&shape.reason).map_err(|why| bad(REASON, &why))
}

/// What the query of a list of summaries says: where the page starts and how many
/// documents it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummariesQuery {
    /// The first page when `after` is not given, else after the id it names.
    pub start: Start,
    /// `limit`, or the default page size when it is not given.
    pub size: PageSize,
}

/// Reads the query of a list of summaries: `after`, an id, and `limit`, a number of
/// documents from 1 to [`PageSize::MAX`]. Both are optional.
///
/// # Errors
///
/// [`QueryError`] for a parameter that is not taken or given twice, an `after` that is not
/// an id, or a `limit` that is not a whole number or is out of range.
pub fn summaries(raw: Option<&str>) -> Result<SummariesQuery, QueryError> {
    let shape = SummariesQueryDto::from_pairs(decoded(raw))?;
    let start = match shape.after {
        None => Start::First,
        Some(text) => Start::After(document_id(AFTER, &text)?),
    };
    let size = match shape.limit {
        None => PageSize::DEFAULT,
        // The error of `PageSize::new` repeats the number, and a `QueryError` never repeats
        // the value: the rule alone is said.
        Some(count) => PageSize::new(count).map_err(|_| {
            bad(
                LIMIT,
                &format_args!("a page holds from 1 to {} documents", PageSize::MAX.get()),
            )
        })?,
    };
    Ok(SummariesQuery { start, size })
}

/// Reads the query of an unlink: the link.
///
/// # Errors
///
/// [`QueryError`] for a parameter that is not taken, given twice, missing or not
/// valid.
pub fn unlink(raw: Option<&str>) -> Result<Uri, QueryError> {
    let shape = UnlinkQueryDto::from_pairs(decoded(raw))?;
    Uri::new(&shape.uri).map_err(|why| bad(URI, &why))
}
