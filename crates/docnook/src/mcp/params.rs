//! What each tool is given: the parameter shapes (which are also the JSON Schema the client
//! shows the model), and the one place each of them becomes a value of the model, through
//! the constructor of the value, so that what comes out meets its rules: [`InputError`] says
//! which argument broke which rule.

use docnook::api::{LevelDto, OriginDto, parse};
use docnook::app::{PageSize, PageSizeError, Start};
use docnook::client::{self, Meta, UploadError};
use docnook::domain::{DocumentId, Level, Reason, Uri, ValueError};
use schemars::JsonSchema;
use serde::Deserialize;
use thiserror::Error;

/// The most bytes of text a `doc_add` takes as its `content`.
pub const CONTENT_LIMIT: usize = 64 * 1024;

/// Which argument is wrong, and the rule it breaks. A sentence does not repeat the value.
#[derive(Debug, Error)]
pub enum InputError {
    /// `media_type`, `file_name`, `origin` or `level`: read by the client, which reads them
    /// for the command as well.
    #[error(transparent)]
    Call(#[from] client::InputError),
    /// `id`.
    #[error("the id is not valid: {0}")]
    Id(#[source] parse::ParseError),
    /// `limit`.
    #[error("the limit is not valid: {0}")]
    Limit(#[source] PageSizeError),
    /// `uri`.
    #[error("the link is not valid: {0}")]
    Uri(#[source] ValueError),
    /// `reason`.
    #[error("the reason is not valid: {0}")]
    Reason(#[source] ValueError),
    /// `content` is longer than a tool takes.
    #[error("the content is longer than {limit} bytes; add it from a file")]
    ContentTooLarge {
        /// The most bytes taken.
        limit: usize,
    },
    /// The upload could not be made from what was given.
    #[error("the document could not be prepared: {0}")]
    Upload(#[source] UploadError),
}

/// What `doc_add` is given.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddParams {
    /// Where the bytes come from: `{"path": "<file in the root>"}` or `{"content": "<text>"}`.
    pub source: Source,
    /// The media type, `type/subtype` with no parameters (`text/markdown`, `application/pdf`).
    /// A file is `application/octet-stream` and text is `text/plain` when this is not given:
    /// the type is never guessed from the content.
    pub media_type: Option<String>,
    /// The file name to record. The last element of the path when `source` is a path.
    pub file_name: Option<String>,
    /// Where the document came from. By hand when it is not given.
    pub origin: Option<OriginParam>,
}

/// Where the bytes of an add come from.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Source {
    /// A regular file in the root of the server's files, by its path relative to it.
    Path(PathSource),
    /// Text, at most 64 KiB. Bigger text, and anything that is not text, is added from a file.
    Content(ContentSource),
}

/// A file in the root.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathSource {
    /// The path, relative to the root, with no `..`. A symbolic link anywhere in it is refused.
    pub path: String,
}

/// Text.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContentSource {
    /// The text, kept as UTF-8 exactly as given.
    pub content: String,
}

/// Where a document came from.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OriginParam {
    /// Added by hand, with nothing further to say.
    ByHand,
    /// Fetched from a URL.
    Fetched {
        /// Where the bytes were fetched from.
        url: String,
        /// When, in milliseconds since the Unix epoch.
        retrieved_at: i64,
    },
    /// Made from another document by a tool.
    Derived {
        /// The id of the document this was made from.
        from: String,
        /// The name of the tool.
        tool: String,
        /// The version of the tool.
        version: String,
    },
}

/// A document, by its id.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdParams {
    /// The id: `sha256:` and 64 lowercase hex digits.
    pub id: String,
}

/// What `doc_list` is given.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListParams {
    /// The id to start after, from the `next` of the previous page. The first page when it is
    /// not given.
    pub after: Option<String>,
    /// The most documents of the page. The description of the tool says the range, and the
    /// number when it is not given.
    pub limit: Option<u32>,
}

/// What `doc_save` is given.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SaveParams {
    /// The id of the document.
    pub id: String,
    /// Where to write it: a path relative to the root, with no `..`, of a file that is not
    /// there yet. A file that is there is never replaced.
    pub to: String,
}

/// What `doc_link` and `doc_unlink` are given.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LinkParams {
    /// The id of the document.
    pub id: String,
    /// The link, such as a URL or a `doc:sha256:` reference.
    pub uri: String,
}

/// What `doc_remove` is given.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RemoveParams {
    /// The id of the document.
    pub id: String,
    /// Why it is removed. It is recorded for good.
    pub reason: String,
}

/// What `doc_verify` and `doc_set_aside` are given.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LevelParams {
    /// How much to look into.
    pub level: LevelParam,
}

/// How much a verify looks into.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LevelParam {
    /// Ask the size of each document.
    Exists,
    /// Read and hash each document.
    Content,
    /// Read and hash one part of the documents and ask the size of the rest.
    Sample {
        /// Which part, counting from zero.
        part: u64,
        /// How many parts there are.
        of: u64,
    },
}

/// The id a text names.
pub fn document_id(text: &str) -> Result<DocumentId, InputError> {
    parse::document_id(text).map_err(InputError::Id)
}

/// Where a page starts: the first, or after the id the text names.
pub fn start(after: Option<&str>) -> Result<Start, InputError> {
    match after {
        None => Ok(Start::First),
        Some(text) => Ok(Start::After(document_id(text)?)),
    }
}

/// How many documents a page holds: `limit`, whose range is the type's to say, or `default`.
pub fn page_size(limit: Option<u32>, default: PageSize) -> Result<PageSize, InputError> {
    match limit {
        None => Ok(default),
        Some(count) => PageSize::new(count).map_err(InputError::Limit),
    }
}

/// The link a text names.
pub fn link(text: &str) -> Result<Uri, InputError> {
    Uri::new(text).map_err(InputError::Uri)
}

/// The reason a text gives.
pub fn reason(text: &str) -> Result<Reason, InputError> {
    Reason::new(text).map_err(InputError::Reason)
}

/// The level the parameter names: made into the shape of the surface, and read by the one
/// reading of a level, `client::level`.
pub fn level(param: &LevelParam) -> Result<Level, InputError> {
    let shape = match param {
        LevelParam::Exists => LevelDto::Exists,
        LevelParam::Content => LevelDto::Content,
        LevelParam::Sample { part, of } => LevelDto::Sample {
            part: *part,
            of: *of,
        },
    };
    Ok(client::level(&shape)?)
}

/// What is said of the bytes of an add besides the bytes: the parameters are made into the
/// shapes of the surface, and read by the one reading of them, `Meta::from_parts`.
pub fn meta(params: &AddParams) -> Result<Meta, InputError> {
    let origin = match &params.origin {
        None | Some(OriginParam::ByHand) => OriginDto::ByHand,
        Some(OriginParam::Fetched { url, retrieved_at }) => OriginDto::Fetched {
            url: url.clone(),
            retrieved_at: *retrieved_at,
        },
        Some(OriginParam::Derived {
            from,
            tool,
            version,
        }) => OriginDto::Derived {
            from: from.clone(),
            tool: tool.clone(),
            version: version.clone(),
        },
    };
    Ok(Meta::from_parts(
        params.media_type.as_deref(),
        params.file_name.as_deref(),
        &origin,
    )?)
}
