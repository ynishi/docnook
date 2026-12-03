//! Shape to domain, for the shapes a client sends and for the parts of a record
//! that a domain value can be rebuilt from.
//!
//! Every function checks through the constructor of the domain value, so a value
//! that comes out satisfies its rules, and the first rule that fails is the
//! [`ParseError`]. Nothing here reads a query string: how text in a URL becomes
//! these values is the business of the layer that has the URL.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use thiserror::Error;

use super::dto::{
    AdditionDto, CompletenessDto, EntryDto, EntryKindDto, LevelDto, LinkRequestDto, OriginDto,
    UnknownDto, UnreadableDto, VerdictDto, VerifyRequestDto,
};
use crate::app::Verdict;
use crate::domain::{
    Actor, Addition, ByteSize, Completeness, DocumentId, Entry, EntryError, EntryKind, FetchedUrl,
    FileName, IdError, Level, MediaType, Origin, Reason, Sample, SampleError, Timestamp, Tool,
    UnknownKind, Uri, ValueError,
};

/// A shape that does not make a domain value.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ParseError {
    /// An id is not `sha256:` and 64 lowercase hex digits.
    #[error(transparent)]
    Id(#[from] IdError),
    /// A value breaks the rules of its type.
    #[error(transparent)]
    Value(#[from] ValueError),
    /// The entry contradicts itself.
    #[error(transparent)]
    Entry(#[from] EntryError),
    /// The sample is not one part of one or more parts.
    #[error(transparent)]
    Sample(#[from] SampleError),
    /// A field that holds bytes is not base64.
    #[error("the {what} is not valid base64")]
    Base64 {
        /// Which field.
        what: &'static str,
    },
}

/// The id a text names.
///
/// # Errors
///
/// [`ParseError::Id`] when the text is not an id.
pub fn document_id(text: &str) -> Result<DocumentId, ParseError> {
    Ok(text.parse()?)
}

/// The link a text names.
///
/// # Errors
///
/// [`ParseError::Value`] when the text is not a URI.
pub fn uri(text: &str) -> Result<Uri, ParseError> {
    Ok(Uri::new(text)?)
}

/// What an add stated.
///
/// # Errors
///
/// [`ParseError::Value`] when the media type or the file name breaks its rules.
pub fn addition(dto: &AdditionDto) -> Result<Addition, ParseError> {
    let file_name = dto.file_name.as_deref().map(FileName::new).transpose()?;
    Ok(Addition::new(
        ByteSize::new(dto.size),
        MediaType::new(&dto.media_type)?,
        file_name,
    ))
}

/// An origin.
///
/// # Errors
///
/// [`ParseError::Id`] or [`ParseError::Value`] when a part breaks its rules.
pub fn origin(dto: &OriginDto) -> Result<Origin, ParseError> {
    Ok(match dto {
        OriginDto::ByHand => Origin::ByHand,
        OriginDto::Fetched { url, retrieved_at } => Origin::Fetched {
            url: FetchedUrl::new(url)?,
            retrieved_at: Timestamp::from_unix_millis(*retrieved_at),
        },
        OriginDto::Derived {
            from,
            tool,
            version,
        } => Origin::Derived {
            from: document_id(from)?,
            tool: Tool::new(tool, version)?,
        },
    })
}

/// A level.
///
/// # Errors
///
/// [`ParseError::Sample`] when the sample is not one part of one or more.
pub fn level(dto: &LevelDto) -> Result<Level, ParseError> {
    Ok(match dto {
        LevelDto::Exists => Level::Exists,
        LevelDto::Content => Level::Content,
        LevelDto::Sample { part, of } => Level::Sample(Sample::new(*part, *of)?),
    })
}

/// The verdict a shape stands for. A client reads the verdict of a report here, and
/// does not decide it again from the lines.
#[must_use]
pub fn verdict(dto: VerdictDto) -> Verdict {
    match dto {
        VerdictDto::Clean => Verdict::Clean,
        VerdictDto::NeedsAttention => Verdict::NeedsAttention,
    }
}

/// The completeness a shape stands for: the judgement the domain made of the record,
/// given back as the domain's value. A client does not decide it again from the
/// unknown entries and the unreadable items.
#[must_use]
pub fn completeness(dto: CompletenessDto) -> Completeness {
    match dto {
        CompletenessDto::Complete => Completeness::Complete,
        CompletenessDto::Partial => Completeness::Partial,
    }
}

fn bytes(text: &str, what: &'static str) -> Result<Vec<u8>, ParseError> {
    STANDARD
        .decode(text)
        .map_err(|_| ParseError::Base64 { what })
}

fn kind(dto: &EntryKindDto) -> Result<EntryKind, ParseError> {
    Ok(match dto {
        EntryKindDto::Added { addition: stated } => EntryKind::Added(addition(stated)?),
        EntryKindDto::Origin { origin: found } => EntryKind::Origin(origin(found)?),
        EntryKindDto::LinkAdded { uri: text } => EntryKind::LinkAdded(uri(text)?),
        EntryKindDto::LinkRemoved { uri: text } => EntryKind::LinkRemoved(uri(text)?),
        EntryKindDto::Removed { reason } => EntryKind::Removed(Reason::new(reason)?),
        EntryKindDto::SetAside { actual } => EntryKind::SetAside {
            actual: document_id(actual)?,
        },
        EntryKindDto::Unknown { name, payload } => EntryKind::Unknown {
            kind: UnknownKind::new(name)?,
            payload: bytes(payload, "payload")?,
        },
    })
}

/// An entry.
///
/// # Errors
///
/// [`ParseError`] when a part breaks its rules or the entry contradicts itself.
pub fn entry(dto: &EntryDto) -> Result<Entry, ParseError> {
    Ok(Entry::new(
        document_id(&dto.document)?,
        Timestamp::from_unix_millis(dto.at),
        Actor::new(&dto.actor)?,
        kind(&dto.kind)?,
    )?)
}

/// The entry of an unknown kind that a record carries, about `document`: the kind
/// name and the payload as they were stored.
///
/// # Errors
///
/// [`ParseError`] when the actor or the kind name breaks its rules or the payload
/// is not base64.
pub fn unknown(document: &DocumentId, dto: &UnknownDto) -> Result<Entry, ParseError> {
    Ok(Entry::new(
        document.clone(),
        Timestamp::from_unix_millis(dto.at),
        Actor::new(&dto.actor)?,
        EntryKind::Unknown {
            kind: UnknownKind::new(&dto.kind)?,
            payload: bytes(&dto.payload, "payload")?,
        },
    )?)
}

/// The bytes of an unreadable item exactly as they were stored.
///
/// # Errors
///
/// [`ParseError::Base64`] when `raw` is not base64.
pub fn unreadable_raw(dto: &UnreadableDto) -> Result<Vec<u8>, ParseError> {
    bytes(&dto.raw, "raw")
}

/// The link a request names.
///
/// # Errors
///
/// [`ParseError::Value`] when the text is not a URI.
pub fn link_request(dto: &LinkRequestDto) -> Result<Uri, ParseError> {
    uri(&dto.uri)
}

/// The level a verify request asks for, and whether it sets aside.
///
/// # Errors
///
/// [`ParseError::Sample`] when the level is a sample that is not one part of one or
/// more.
pub fn verify_request(dto: &VerifyRequestDto) -> Result<(Level, bool), ParseError> {
    Ok((level(&dto.level)?, dto.set_aside))
}
