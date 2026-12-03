//! The JSON shapes themselves. They hold no rule: a field is a number, a string or
//! another shape, and what a string means is decided by [`parse`](super::parse)
//! when it goes in and by [`from_domain`](super::from_domain) when it comes out.
//!
//! A shape that is one of several is an enum tagged by `"kind"`, so that a client
//! can tell the cases apart without guessing from which fields are present. A
//! shape that is only a name (`completeness`, `check`) is the string of that name.
//! Times are milliseconds since the Unix epoch, ids are `sha256:<64 hex digits>`,
//! and bytes that are not text are standard base64.

use serde::{Deserialize, Serialize};

/// A fact an entry stated, with when and by whom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedDto<T> {
    /// When the entry that stated it was written.
    pub at: i64,
    /// Who wrote that entry.
    pub actor: String,
    /// The fact.
    pub value: T,
}

/// What one add stated about the bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdditionDto {
    /// The size, in bytes.
    pub size: u64,
    /// The media type, in lowercase.
    pub media_type: String,
    /// The file name the bytes had, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

/// Where a document came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OriginDto {
    /// Added by hand, with nothing further to say.
    ByHand,
    /// Fetched from a URL, which is kept as it was given.
    Fetched {
        /// Where the bytes were fetched from.
        url: String,
        /// When they were fetched.
        retrieved_at: i64,
    },
    /// Made from another document by a tool.
    Derived {
        /// The id of the document this one was made from.
        from: String,
        /// The name of the tool.
        tool: String,
        /// The version of the tool.
        version: String,
    },
}

impl OriginDto {
    /// Which kind of origin this is.
    #[must_use]
    pub fn kind(&self) -> OriginKindDto {
        match self {
            Self::ByHand => OriginKindDto::ByHand,
            Self::Fetched { .. } => OriginKindDto::Fetched,
            Self::Derived { .. } => OriginKindDto::Derived,
        }
    }
}

/// The kinds of origin, by the name each has: the `"kind"` of an [`OriginDto`] in JSON,
/// and the value of `origin` in the query of an add. One definition of the names, so
/// that what a client reads and what a client writes cannot differ; a test pins it to
/// the tag serde writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginKindDto {
    /// Added by hand.
    ByHand,
    /// Fetched from a URL.
    Fetched,
    /// Made from another document by a tool.
    Derived,
}

/// A name that is not the name of a kind of origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not the name of a kind of origin")]
pub struct UnknownOriginKind;

impl OriginKindDto {
    /// Every kind, in the order a client is told them.
    pub const ALL: [Self; 3] = [Self::ByHand, Self::Fetched, Self::Derived];

    /// The name of the kind.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ByHand => "by_hand",
            Self::Fetched => "fetched",
            Self::Derived => "derived",
        }
    }

    /// The names of every kind, for a sentence that tells which are allowed.
    #[must_use]
    pub fn choices() -> String {
        Self::ALL
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl std::str::FromStr for OriginKindDto {
    type Err = UnknownOriginKind;

    fn from_str(text: &str) -> Result<Self, UnknownOriginKind> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or(UnknownOriginKind)
    }
}

/// What was stored when a removal took effect, with the removal itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalDto {
    /// The reason, and when and by whom it was recorded.
    pub removal: RecordedDto<String>,
    /// What was stored before, when an add had been seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<RecordedDto<AdditionDto>>,
}

/// What was stored when a set-aside took effect, with the set-aside itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetAsideNoteDto {
    /// The id the moved bytes hash to, and when and by whom it was recorded.
    pub set_aside: RecordedDto<String>,
    /// What was stored before, when an add had been seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<RecordedDto<AdditionDto>>,
}

/// The state of a document's bytes, as its record says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContentDto {
    /// No add and no removal has been seen.
    Absent,
    /// The bytes are stored, as this add stated.
    Stored(RecordedDto<AdditionDto>),
    /// The bytes were removed.
    Removed(RemovalDto),
    /// The bytes did not match their name and were set aside.
    SetAside(SetAsideNoteDto),
}

/// What an entry states.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EntryKindDto {
    /// The bytes were added.
    Added {
        /// What the add stated.
        addition: AdditionDto,
    },
    /// The document has an origin.
    Origin {
        /// The origin.
        origin: OriginDto,
    },
    /// A link was attached.
    LinkAdded {
        /// The link.
        uri: String,
    },
    /// A link was taken off.
    LinkRemoved {
        /// The link.
        uri: String,
    },
    /// The bytes were removed.
    Removed {
        /// Why.
        reason: String,
    },
    /// Bytes that did not match their name were set aside.
    SetAside {
        /// The id the moved bytes hash to.
        actual: String,
    },
    /// A kind this version does not know, whole.
    Unknown {
        /// The kind name as stored.
        name: String,
        /// The payload exactly as stored, in base64.
        payload: String,
    },
}

/// One entry: which document, when, who, and what.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryDto {
    /// The id of the document the entry is about.
    pub document: String,
    /// When the entry was written.
    pub at: i64,
    /// Who wrote it.
    pub actor: String,
    /// What it states.
    #[serde(flatten)]
    pub kind: EntryKindDto,
}

/// A disagreement between facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConflictDto {
    /// An entry about another document was found among this document's items.
    Foreign {
        /// The entry, not applied.
        entry: EntryDto,
    },
    /// An add states a size other than the first add's.
    SizeDisagrees {
        /// The size the first add stated.
        first: u64,
        /// The entry whose add disagrees.
        entry: EntryDto,
    },
}

/// Whether a record accounts for everything that was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletenessDto {
    /// Every stored item was read and understood.
    Complete,
    /// Some item was unreadable or of an unknown kind; the rest was computed
    /// without it.
    Partial,
}

/// An entry of a kind this version does not know, kept whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownDto {
    /// When the entry was written.
    pub at: i64,
    /// Who wrote it.
    pub actor: String,
    /// The kind name as stored.
    pub kind: String,
    /// The payload exactly as stored, in base64.
    pub payload: String,
}

/// Which family of reason made a stored item unreadable. The rules that failed
/// are in the stored text, which `raw` keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhyDto {
    /// The bytes are not in the stored form at all.
    Undecodable,
    /// A stored id or reference is not valid.
    Id,
    /// A stored value breaks the rules of its type.
    Value,
    /// The stored fields do not make a well-formed entry.
    Entry,
}

/// A stored item that could not be read as an entry, kept as stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadableDto {
    /// The bytes exactly as stored, in base64.
    pub raw: String,
    /// Why the item is unreadable.
    pub why: WhyDto,
}

/// What is known about one document besides its bytes.
///
/// A record that is [`Partial`](CompletenessDto::Partial) says so, and carries
/// the entries of an unknown kind and the unreadable items as they were stored,
/// so that a client that shows or acts on it can pass them on unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordDto {
    /// The id of the document.
    pub document: String,
    /// The state of the bytes.
    pub content: ContentDto,
    /// Every add, in order.
    pub additions: Vec<RecordedDto<AdditionDto>>,
    /// Every removal, in order.
    pub removals: Vec<RecordedDto<String>>,
    /// Every set-aside, in order: the id each set of moved bytes hashes to.
    pub set_asides: Vec<RecordedDto<String>>,
    /// Every origin, in order.
    pub origins: Vec<RecordedDto<OriginDto>>,
    /// The links in the set now.
    pub links: Vec<String>,
    /// Facts that disagree.
    pub conflicts: Vec<ConflictDto>,
    /// Whether anything was left out.
    pub completeness: CompletenessDto,
    /// The latest time among the entries that were applied.
    #[serde(default)]
    pub last_at: Option<i64>,
    /// Entries of a kind this version does not know.
    pub unknown: Vec<UnknownDto>,
    /// Stored items that could not be read.
    pub unreadable: Vec<UnreadableDto>,
}

/// Whether an add wrote the bytes or found them already stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BytesWriteDto {
    /// The bytes were not stored, and were written and read back.
    Written,
    /// The bytes were stored and hashed to the id, so nothing was written.
    AlreadyIntact,
}

/// Which entries an add wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WroteDto {
    /// The document was not stored, so the add and its origin were recorded.
    AdditionAndOrigin,
    /// The document was stored, so only the origin was recorded; the media type
    /// and file name of this add were recorded nowhere.
    OriginOnly,
}

/// What an add did, and the record afterwards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedDto {
    /// The record, read back after the entries were written.
    pub record: RecordDto,
    /// Whether the bytes were written or already there.
    pub bytes: BytesWriteDto,
    /// Which entries were written.
    pub wrote: WroteDto,
}

/// What a get found. The bytes themselves are the body of the response and are
/// not in this shape: `Bytes` says how long they are and what the record states
/// for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FetchedDto {
    /// The document is stored and its bytes are intact.
    Bytes {
        /// How long they are.
        size: u64,
        /// The add the record states for them: their media type and file name.
        added: RecordedDto<AdditionDto>,
    },
    /// The record does not say the document is stored.
    NotStored {
        /// What the record says instead.
        content: ContentDto,
    },
    /// The record says the document is stored and the place has no bytes.
    Missing {
        /// The add the record states.
        added: RecordedDto<AdditionDto>,
    },
    /// The record says the document is stored and the bytes do not hash to its
    /// id. They are not returned.
    Corrupt {
        /// The add the record states.
        added: RecordedDto<AdditionDto>,
    },
}

/// What a remove did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemovedDto {
    /// The removal was recorded and the bytes were deleted, or were gone.
    Removed {
        /// The record read back.
        record: RecordDto,
    },
    /// An earlier removal had been recorded and not finished; this call finished
    /// it and wrote no entry.
    Completed {
        /// The record.
        record: RecordDto,
    },
    /// There was nothing to do.
    NothingToRemove {
        /// The record.
        record: RecordDto,
    },
}

/// Whether a verify found something that needs a person's attention, as
/// [`Report::verdict`](crate::app::Report::verdict) decides it. It is in the shape of
/// a report so that a client reads the decision and does not make it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictDto {
    /// Every document is as its record says, or was set aside.
    Clean,
    /// Some document is not as its record says, could not be checked, or was
    /// set aside with a result that leaves it unsettled.
    NeedsAttention,
}

/// How much of a place a verify looks into.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LevelDto {
    /// Every document is only sized.
    Exists,
    /// Every document is read and hashed.
    Content,
    /// One part of the documents is read and hashed, the rest only sized.
    Sample {
        /// Which part, counting from zero.
        part: u64,
        /// How many parts there are.
        of: u64,
    },
}

/// What kind of look was taken at one document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckDto {
    /// The bytes were read and hashed.
    Read,
    /// Only their size was asked.
    Size,
}

/// What it means that there are bytes the record does not say are stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnexpectedDto {
    /// A removal was recorded and not finished.
    UnfinishedRemoval(RemovalDto),
    /// No add is in force.
    Unrecorded,
}

/// Bytes that do not hash to the id they are under, with what the record said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorruptionDto {
    /// The id the stored bytes hash to.
    pub actual: String,
    /// What the record said about the bytes.
    pub was: ContentDto,
}

/// What the check of one document found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingDto {
    /// The record says stored and the bytes are as they should be.
    Healthy,
    /// The record says stored and the size is not the recorded one.
    SizeMismatch {
        /// How long the stored bytes are.
        stored: u64,
        /// The add the record states.
        recorded: RecordedDto<AdditionDto>,
    },
    /// There are bytes the record does not say are stored.
    Unexpected {
        /// Why they are not expected.
        why: UnexpectedDto,
    },
    /// The bytes do not hash to the id.
    Corrupt {
        /// What was found.
        corruption: CorruptionDto,
    },
    /// The record says stored and there are no bytes.
    Missing {
        /// The add the record states.
        added: RecordedDto<AdditionDto>,
    },
    /// The record does not say stored and there are no bytes.
    NotStored {
        /// What the record says instead.
        content: ContentDto,
    },
}

/// How a call to a place failed. The place's own error is not carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocationKindDto {
    /// The place could not be reached or did not answer in time.
    Unavailable,
    /// The place refused the call.
    Denied,
    /// Any other failure.
    Other,
}

/// Why no set-aside was tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotTriedDto {
    /// No time after the entries already read can be made.
    TimeExhausted,
    /// The entry could not be made.
    Entry,
}

/// What became of one attempt to set aside corrupt bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttemptDto {
    /// The bytes were moved and the entry was written.
    Moved,
    /// The bytes were moved and the entry could not be written.
    MovedUnrecorded {
        /// How the write failed.
        error: LocationKindDto,
    },
    /// The name holds bytes of another version than the one read.
    Changed,
    /// The name holds nothing.
    Gone,
    /// No attempt was made.
    NotTried {
        /// Why.
        why: NotTriedDto,
    },
    /// The place failed while it moved the bytes; where they are is not known.
    Indeterminate {
        /// How it failed.
        error: LocationKindDto,
    },
}

/// Why one document could not be checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemErrorDto {
    /// The place failed while the document was read.
    Location {
        /// How it failed.
        error: LocationKindDto,
    },
    /// The digest was not computed.
    Digest,
    /// The document's entries kept changing while it was checked.
    Changing,
}

/// One document's line of a report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LineDto {
    /// The document was checked and nothing was set aside.
    Found {
        /// The document.
        id: String,
        /// What kind of look was taken.
        check: CheckDto,
        /// What it found.
        finding: FindingDto,
        /// Whether the record the finding was judged against is partial.
        completeness: CompletenessDto,
    },
    /// The document's bytes were corrupt and a set-aside was tried.
    SetAsideTried {
        /// The document.
        id: String,
        /// What was found.
        corruption: CorruptionDto,
        /// Whether the record the finding was judged against is partial.
        completeness: CompletenessDto,
        /// What became of the attempt.
        attempt: AttemptDto,
    },
    /// The document could not be checked.
    Unchecked {
        /// The document.
        id: String,
        /// Why.
        error: ItemErrorDto,
    },
}

/// How many lines of a report are of each kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CountsDto {
    /// Stored and as it should be.
    pub healthy: u64,
    /// A size other than the recorded one.
    pub size_mismatch: u64,
    /// Bytes the record does not say are stored.
    pub unexpected: u64,
    /// Recorded as stored, no bytes.
    pub missing: u64,
    /// Not recorded as stored, no bytes.
    pub not_stored: u64,
    /// Corrupt bytes, left where they are.
    pub corrupt: u64,
    /// Corrupt bytes for which a set-aside was tried.
    pub set_aside_tried: u64,
    /// Documents that could not be checked.
    pub unchecked: u64,
    /// The number of lines.
    pub total: u64,
}

/// What a verify found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDto {
    /// The level that was run.
    pub level: LevelDto,
    /// A line for each document, in the order of their ids.
    pub lines: Vec<LineDto>,
    /// How many lines are of each kind.
    pub counts: CountsDto,
    /// Whether anything in the lines needs attention. The one decision is
    /// [`Report::verdict`](crate::app::Report::verdict); a client reads it here.
    pub verdict: VerdictDto,
}

/// The documents a space holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListDto {
    /// Their ids, in order.
    pub documents: Vec<String>,
}

/// What one document of a list shows: the part of its [`RecordDto`] that says what the
/// document is and whether the record can be trusted as it stands.
///
/// The fields are those of the record, with the same names and shapes. A record that is
/// [`Partial`](CompletenessDto::Partial) passes on what it could not read in `unknown`
/// and `unreadable`, as a record does; both are empty for a complete one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryDto {
    /// The id of the document.
    pub document: String,
    /// The state of the bytes. The name, media type and size of the document are in
    /// the add it holds.
    pub content: ContentDto,
    /// Facts that disagree, such as adds that state different sizes.
    pub conflicts: Vec<ConflictDto>,
    /// Whether anything was left out.
    pub completeness: CompletenessDto,
    /// The latest time among the entries that were applied.
    #[serde(default)]
    pub last_at: Option<i64>,
    /// Entries of a kind this version does not know.
    pub unknown: Vec<UnknownDto>,
    /// Stored items that could not be read.
    pub unreadable: Vec<UnreadableDto>,
}

/// What follows a page of summaries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NextDto {
    /// The page holds the last document.
    End,
    /// There is more: the next page starts after this document.
    After {
        /// The id to start after.
        document: String,
    },
}

/// One page of the documents of a space, each with its summary, in the order of their
/// ids. A listing is not a snapshot: see `Library::summaries`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummariesDto {
    /// The summaries of the page.
    pub summaries: Vec<SummaryDto>,
    /// Whether there is another page, and where it starts.
    pub next: NextDto,
}

/// Why a call failed, for a client to read.
///
/// `code` is text, not an [`ErrorCodeDto`], so that a client reads an answer of a
/// later version of the server whose code it does not know; it reads the text with
/// `ErrorCodeDto::from_str`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDto {
    /// A short name of the kind of failure, stable across versions: the
    /// [`as_str`](ErrorCodeDto::as_str) of an [`ErrorCodeDto`].
    pub code: String,
    /// A sentence for a person. It names no place and no credential.
    pub message: String,
}

/// The codes of an error answer, by the name each has: the `code` of an
/// [`ErrorDto`]. One definition of the names, so that the server that writes them
/// and a client that reads them cannot differ; the status, the sentence and whether to
/// try again are the server's (`docnook-server`, the table of its `status`), and a client
/// keeps no copy of them.
///
/// A version can add a code. A client that reads a name it does not know has an answer
/// it cannot classify, and says so.
///
/// The names are written once, in [`as_str`](ErrorCodeDto::as_str): the JSON form writes that
/// name, and reads one through `FromStr`, which looks the name up in
/// [`ALL`](ErrorCodeDto::ALL) by `as_str`, so there is no second spelling to drift from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCodeDto {
    /// A query, a path or a JSON value is wrong.
    Invalid,
    /// The request is not authenticated.
    Unauthorized,
    /// The token may not delete.
    Forbidden,
    /// The document is larger than the server takes.
    TooLarge,
    /// The body is longer than the size given.
    SizeMismatch,
    /// The bytes do not hash to the id given.
    DigestMismatch,
    /// A document was said to be derived from itself.
    DerivedFromItself,
    /// The bytes stored under the id do not hash to it.
    Corrupt,
    /// The document is not stored.
    NotStored,
    /// The bytes read back after a write were not intact.
    ReadBackMismatch,
    /// The place refused the call.
    StoreDenied,
    /// The place is unavailable.
    Unavailable,
    /// The server holds as much memory as it may.
    Busy,
    /// The request ran out of time.
    Timeout,
    /// The server failed.
    Internal,
    /// No route has the path.
    NotFound,
    /// The route does not take the method.
    MethodNotAllowed,
}

/// A name that is not the name of an error code this version knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not the name of an error code")]
pub struct UnknownErrorCode;

impl ErrorCodeDto {
    /// Every code.
    pub const ALL: [Self; 17] = [
        Self::Invalid,
        Self::Unauthorized,
        Self::Forbidden,
        Self::TooLarge,
        Self::SizeMismatch,
        Self::DigestMismatch,
        Self::DerivedFromItself,
        Self::Corrupt,
        Self::NotStored,
        Self::ReadBackMismatch,
        Self::StoreDenied,
        Self::Unavailable,
        Self::Busy,
        Self::Timeout,
        Self::Internal,
        Self::NotFound,
        Self::MethodNotAllowed,
    ];

    /// The name of the code, as an [`ErrorDto`] carries it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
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
}

impl std::str::FromStr for ErrorCodeDto {
    type Err = UnknownErrorCode;

    fn from_str(text: &str) -> Result<Self, UnknownErrorCode> {
        Self::ALL
            .into_iter()
            .find(|code| code.as_str() == text)
            .ok_or(UnknownErrorCode)
    }
}

impl std::fmt::Display for ErrorCodeDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for ErrorCodeDto {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ErrorCodeDto {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// The body of a request to attach or take off a link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRequestDto {
    /// The link.
    pub uri: String,
}

/// The body of a request to verify.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRequestDto {
    /// How much to look into.
    pub level: LevelDto,
    /// Whether to set aside the bytes a read proves corrupt. Absent means no.
    #[serde(default)]
    pub set_aside: bool,
}
