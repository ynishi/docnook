//! The stored form: where an item is kept in a place, how an entry is written
//! and read back, and what a place's answer means.
//!
//! Every adapter of this crate keeps the same things under the same names, so
//! that a place can be read by any of them and so that what the domain asks of
//! the boundary that turns stored items into values (the mapper contract in
//! [`docnook_core::domain`]) is kept in one place. This module is that place,
//! and it knows no provider: it takes and gives text, bytes and values of the
//! domain, and the adapters carry them to and from a bucket.
//!
//! # Flow
//!
//! ```text
//! write   Entry --encode--> bytes --Keys::entry--> key        one item per entry
//!                                                             (the key holds the SHA-256 of
//!                                                             the bytes, so the same entry
//!                                                             written twice is one item)
//! read    items found under Keys::entries_of(id)
//!           each: raw bytes --decode--> Decoded               one Decoded per item
//! list    keys found under Keys::bytes_dir / Keys::entries_dir
//!           each: Keys::parse(key) --> KeyOf                  which document, or Foreign
//! answer  what a place said --reply--> Reply                  the only place a status is read
//! ```
//!
//! # The keys
//!
//! Under the [`Prefix`] the person who builds a location chooses (the prefix
//! is where one space lives in a place; nothing here decides it), with `<hex>`
//! the 64 lowercase hex digits of a document's id:
//!
//! ```text
//! <prefix>bytes/<hex>                     the bytes of the document
//! <prefix>entries/<hex>/<e>.json          one entry; <e> is the SHA-256 of the item's bytes
//! <prefix>aside/<hex>/<t>                 bytes that were set aside; <t> is the hex of the
//!                                         Version they were read with
//! ```
//!
//! [`Keys::parse`] is the one place that says what a key is. A key that is
//! none of these is [`KeyOf::Foreign`], and no listing counts it.
//!
//! # The entry
//!
//! An entry is one JSON object, with the fields in this order and nothing
//! else (a field this version does not know makes the item unreadable, so
//! that nothing is dropped when it is read):
//!
//! ```text
//! {"form":1,"document":"sha256:<hex>","at":<unix ms>,"actor":"<text>","kind":"<name>","payload":<by kind>}
//! ```
//!
//! | kind | payload |
//! |---|---|
//! | `added` | `{"size":<n>,"media_type":"<type>","file_name":"<name>"\|null}` |
//! | `origin` | `{"type":"fetched","url":"<url>","retrieved_at":<unix ms>}`, `{"type":"derived","from":"sha256:<hex>","tool_name":"<name>","tool_version":"<version>"}` or `{"type":"by_hand"}` |
//! | `link_added`, `link_removed` | `{"uri":"<uri>"}` |
//! | `removed` | `{"reason":"<text>"}` |
//! | `set_aside` | `{"actual":"sha256:<hex>"}` |
//! | any other name | any JSON value, kept exactly as it was stored |
//!
//! [`decode`] gives the one [`Decoded`] of a stored item, and keeps the
//! promises of the mapper contract:
//!
//! 1. There is one result for each item and none fails as a whole: a thing
//!    that cannot be read is an [`Unreadable`].
//! 2. An unreadable item keeps its bytes as stored and says why (the text is
//!    not an entry of this form, an id or a value breaks its rule, or the
//!    fields do not make an entry).
//! 3. A kind name this module knows is never an `Unknown`, `set_aside`
//!    included: an item of a known kind whose payload cannot be read is an
//!    [`Unreadable`], not an unknown entry.
//! 4. The payload of an unknown entry is the text of the JSON value as it was
//!    stored (through [`serde_json::value::RawValue`]), not read and written
//!    again.
//! 5. An item is read as the item of the document of the place it was found
//!    in, which is the adapter's doing: it reads only under
//!    [`Keys::entries_of`].
//!
//! [`encode`] is the other way and refuses what it cannot write.
//!
//! # What a place answered
//!
//! [`reply`] turns what came back (a status, or the lack of one) into the
//! five [`Reply`] values the adapters branch on. No adapter reads a status
//! itself, so what a 412 or a 404 means is decided here once.
//!
//! # Errors
//!
//! - [`PrefixError`], from [`Prefix::new`]: the text is not a prefix of keys.
//!   Write a prefix that is empty, or names folders made of letters, digits,
//!   `.`, `_` and `-` and ends with `/`.
//! - [`EncodeError`], from [`encode`]: `PayloadNotJson` means the payload of an
//!   unknown entry is not a JSON value, `KnownKindName` that an unknown entry
//!   carries the name of a kind this module knows, so that reading it back
//!   would give another entry. Fix it where the entry was made.

use std::collections::BTreeSet;

use docnook_core::app::{LocationErrorKind, Version};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Decoded, DocumentId, Entry, EntryKind, FetchedUrl, FileName,
    IdError, MediaType, Origin, Reason, Timestamp, Tool, UnknownKind, Unreadable, UnreadableWhy,
    Uri, ValueError,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// The longest prefix, in bytes.
const PREFIX_MAX: usize = 512;

/// The number of the form this module writes, and the only one it reads.
const FORM: u64 = 1;

/// Where in a place one space lives: empty, or folders that end with `/`.
///
/// It is chosen by whoever builds a location, never by a call. The characters
/// are the ones a key may hold without being escaped anywhere on the way to
/// the place: letters, digits, `.`, `_`, `-` and the `/` between folders. No
/// folder is empty, `.` or `..`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Prefix(String);

impl Prefix {
    /// Checks `text` against the rules of a prefix.
    ///
    /// # Errors
    ///
    /// [`PrefixError`] when the text is longer than 512 bytes, holds another
    /// character than the ones above, starts with `/`, has an empty folder or a
    /// folder named `.` or `..`, or is not empty and does not end with `/`.
    pub fn new(text: &str) -> Result<Self, PrefixError> {
        if text.len() > PREFIX_MAX {
            return Err(PrefixError::TooLong { found: text.len() });
        }
        if let Some((at, _)) = text
            .char_indices()
            .find(|&(_, c)| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/')))
        {
            return Err(PrefixError::Forbidden { at });
        }
        if text.is_empty() {
            return Ok(Self(String::new()));
        }
        if text.starts_with('/') {
            return Err(PrefixError::LeadingSlash);
        }
        let Some(folders) = text.strip_suffix('/') else {
            return Err(PrefixError::NotFolder);
        };
        if folders
            .split('/')
            .any(|folder| matches!(folder, "" | "." | ".."))
        {
            return Err(PrefixError::BadFolder);
        }
        Ok(Self(text.to_owned()))
    }

    /// The prefix as written: empty, or ending with `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Text that is not a [`Prefix`]. How to fix each is in the module doc.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PrefixError {
    /// The text is longer than the limit.
    #[error("the prefix is {found} bytes long, the limit is 512")]
    TooLong {
        /// The length found, in bytes.
        found: usize,
    },
    /// A character is not one a prefix may hold.
    #[error("the prefix has a character that is not allowed at byte {at}")]
    Forbidden {
        /// Byte position of the first such character.
        at: usize,
    },
    /// The text starts with `/`.
    #[error("a prefix starts with a folder name, not with `/`")]
    LeadingSlash,
    /// The text is not empty and does not end with `/`.
    #[error("a prefix that is not empty ends with `/`")]
    NotFolder,
    /// A folder is empty, `.` or `..`.
    #[error("a folder of a prefix is empty, `.` or `..`")]
    BadFolder,
}

/// What a key in a place is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOf {
    /// The bytes of the document.
    Bytes(DocumentId),
    /// An item of the entries of the document.
    Entry(DocumentId),
    /// Bytes that were set aside from under the document's name.
    Aside(DocumentId),
    /// Anything else: not an item of this form, under this prefix or not.
    Foreign,
}

/// The folders of a space, and their names: the one definition, which the
/// makers of a key and [`Keys::parse`] both read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Folder {
    /// The bytes of documents.
    Bytes,
    /// The entries of documents.
    Entries,
    /// Bytes that were set aside.
    Aside,
}

impl Folder {
    const ALL: [Folder; 3] = [Folder::Bytes, Folder::Entries, Folder::Aside];

    /// The name the folder has in a key.
    fn name(self) -> &'static str {
        match self {
            Self::Bytes => "bytes",
            Self::Entries => "entries",
            Self::Aside => "aside",
        }
    }

    /// The folder that has `name`, if one does.
    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|folder| folder.name() == name)
    }
}

/// The keys of one space: the one place that makes a key and says what a key
/// is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keys {
    prefix: Prefix,
}

impl Keys {
    /// The keys under `prefix`.
    #[must_use]
    pub fn new(prefix: Prefix) -> Self {
        Self { prefix }
    }

    /// The prefix the keys are under.
    #[must_use]
    pub fn prefix(&self) -> &Prefix {
        &self.prefix
    }

    /// The folder of `kind` under the prefix, ending with `/`: the one place
    /// that joins the prefix and the name of a folder.
    fn dir(&self, kind: Folder) -> String {
        format!("{}{}/", self.prefix.0, kind.name())
    }

    /// The folder of `id` in the folder of `kind`, ending with `/`.
    fn dir_of(&self, kind: Folder, id: &DocumentId) -> String {
        format!("{}{}/", self.dir(kind), hex::encode(id.as_bytes()))
    }

    /// The key of the bytes of `id`.
    #[must_use]
    pub fn bytes(&self, id: &DocumentId) -> String {
        format!("{}{}", self.dir(Folder::Bytes), hex::encode(id.as_bytes()))
    }

    /// The folder every key of bytes is under.
    #[must_use]
    pub fn bytes_dir(&self) -> String {
        self.dir(Folder::Bytes)
    }

    /// The folder every key of an entry is under.
    #[must_use]
    pub fn entries_dir(&self) -> String {
        self.dir(Folder::Entries)
    }

    /// The folder the entries of `id` are under, and only those.
    #[must_use]
    pub fn entries_of(&self, id: &DocumentId) -> String {
        self.dir_of(Folder::Entries, id)
    }

    /// The key of the entry whose stored bytes are `stored`: the same bytes
    /// are always under the same key.
    #[must_use]
    pub fn entry(&self, id: &DocumentId, stored: &[u8]) -> String {
        format!(
            "{}{}.json",
            self.entries_of(id),
            hex::encode(Sha256::digest(stored))
        )
    }

    /// The key bytes that were read as `version` are kept under when they are
    /// set aside from under `id`.
    #[must_use]
    pub fn aside(&self, id: &DocumentId, version: &Version) -> String {
        format!(
            "{}{}",
            self.dir_of(Folder::Aside, id),
            hex::encode(version.as_bytes())
        )
    }

    /// What `key` is.
    #[must_use]
    pub fn parse(&self, key: &str) -> KeyOf {
        let Some(rest) = key.strip_prefix(self.prefix.0.as_str()) else {
            return KeyOf::Foreign;
        };
        let Some((name, rest)) = rest.split_once('/') else {
            return KeyOf::Foreign;
        };
        let Some(folder) = Folder::from_name(name) else {
            return KeyOf::Foreign;
        };
        if folder == Folder::Bytes {
            return id_of_hex(rest).map_or(KeyOf::Foreign, KeyOf::Bytes);
        }
        let Some((digits, item)) = rest.split_once('/') else {
            return KeyOf::Foreign;
        };
        if item.is_empty() {
            return KeyOf::Foreign;
        }
        match (id_of_hex(digits), folder) {
            (Some(id), Folder::Entries) => KeyOf::Entry(id),
            (Some(id), _) => KeyOf::Aside(id),
            (None, _) => KeyOf::Foreign,
        }
    }

    /// The documents that `keys` say have bytes or an entry, once each: what
    /// [`Keys::parse`] makes of each key, with the bytes and entries counted
    /// and the rest left out.
    #[must_use]
    pub fn documents<'a>(&self, keys: impl IntoIterator<Item = &'a str>) -> Vec<DocumentId> {
        keys.into_iter()
            .filter_map(|key| match self.parse(key) {
                KeyOf::Bytes(id) | KeyOf::Entry(id) => Some(id),
                KeyOf::Aside(_) | KeyOf::Foreign => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// The id written as exactly 64 lowercase hex digits.
fn id_of_hex(digits: &str) -> Option<DocumentId> {
    format!("sha256:{digits}").parse().ok()
}

// ---- the entry ----

/// An entry that cannot be written. How to fix each is in the module doc.
#[derive(Debug, Error)]
pub enum EncodeError {
    /// The payload of an unknown entry is not a JSON value.
    #[error("the payload of an entry of the kind `{kind}` is not a JSON value")]
    PayloadNotJson {
        /// The kind name of the entry.
        kind: String,
        /// Why it was refused.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// An entry of an unknown kind carries the name of a known kind.
    #[error("the kind `{kind}` is one this version knows, so it is not unknown")]
    KnownKindName {
        /// The kind name of the entry.
        kind: String,
    },
}

const ADDED: &str = "added";
const ORIGIN: &str = "origin";
const LINK_ADDED: &str = "link_added";
const LINK_REMOVED: &str = "link_removed";
const REMOVED: &str = "removed";
const SET_ASIDE: &str = "set_aside";

fn is_known(kind: &str) -> bool {
    matches!(
        kind,
        ADDED | ORIGIN | LINK_ADDED | LINK_REMOVED | REMOVED | SET_ASIDE
    )
}

#[derive(Serialize)]
struct EntryOut<'a> {
    form: u64,
    document: String,
    at: i64,
    actor: &'a str,
    kind: &'a str,
    payload: PayloadOut<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum PayloadOut<'a> {
    Added {
        size: u64,
        media_type: &'a str,
        file_name: Option<&'a str>,
    },
    Origin(OriginOut<'a>),
    Uri {
        uri: &'a str,
    },
    Removed {
        reason: &'a str,
    },
    SetAside {
        actual: String,
    },
    Raw(&'a RawValue),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum OriginOut<'a> {
    Fetched {
        url: &'a str,
        retrieved_at: i64,
    },
    Derived {
        from: String,
        tool_name: &'a str,
        tool_version: &'a str,
    },
    ByHand,
}

/// The bytes an entry is stored as: one JSON object in the order of the
/// module doc.
///
/// # Errors
///
/// [`EncodeError`] when the entry is of an unknown kind and its payload is not
/// the text of a JSON value, or its kind is the name of a known one. Nothing
/// is written for such an entry.
pub fn encode(entry: &Entry) -> Result<Vec<u8>, EncodeError> {
    let raw;
    let (kind, payload) = match entry.kind() {
        EntryKind::Added(addition) => (
            ADDED,
            PayloadOut::Added {
                size: addition.size().get(),
                media_type: addition.media_type().as_str(),
                file_name: addition.file_name().map(FileName::as_str),
            },
        ),
        EntryKind::Origin(origin) => (
            ORIGIN,
            PayloadOut::Origin(match origin {
                Origin::Fetched { url, retrieved_at } => OriginOut::Fetched {
                    url: url.as_str(),
                    retrieved_at: retrieved_at.unix_millis(),
                },
                Origin::Derived { from, tool } => OriginOut::Derived {
                    from: from.to_string(),
                    tool_name: tool.name(),
                    tool_version: tool.version(),
                },
                Origin::ByHand => OriginOut::ByHand,
            }),
        ),
        EntryKind::LinkAdded(uri) => (LINK_ADDED, PayloadOut::Uri { uri: uri.as_str() }),
        EntryKind::LinkRemoved(uri) => (LINK_REMOVED, PayloadOut::Uri { uri: uri.as_str() }),
        EntryKind::Removed(reason) => (
            REMOVED,
            PayloadOut::Removed {
                reason: reason.as_str(),
            },
        ),
        EntryKind::SetAside { actual } => (
            SET_ASIDE,
            PayloadOut::SetAside {
                actual: actual.to_string(),
            },
        ),
        EntryKind::Unknown { kind, payload } => {
            if is_known(kind.as_str()) {
                return Err(EncodeError::KnownKindName {
                    kind: kind.as_str().to_owned(),
                });
            }
            raw = std::str::from_utf8(payload)
                .map_err(|e| e.to_string())
                .and_then(|text| RawValue::from_string(text.to_owned()).map_err(|e| e.to_string()))
                .map_err(|why| EncodeError::PayloadNotJson {
                    kind: kind.as_str().to_owned(),
                    source: why.into(),
                })?;
            (kind.as_str(), PayloadOut::Raw(&raw))
        }
    };
    let out = EntryOut {
        form: FORM,
        document: entry.document().to_string(),
        at: entry.at().unix_millis(),
        actor: entry.actor().as_str(),
        kind,
        payload,
    };
    serde_json::to_vec(&out).map_err(|e| EncodeError::PayloadNotJson {
        kind: kind.to_owned(),
        source: Box::new(e),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryIn {
    form: u64,
    document: String,
    at: i64,
    actor: String,
    kind: String,
    payload: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddedIn {
    size: u64,
    media_type: String,
    file_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum OriginIn {
    Fetched {
        url: String,
        retrieved_at: i64,
    },
    Derived {
        from: String,
        tool_name: String,
        tool_version: String,
    },
    ByHand,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UriIn {
    uri: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemovedIn {
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetAsideIn {
    actual: String,
}

/// Why a stored item is unreadable, as the pieces of reading it name it.
enum Why {
    Undecodable,
    Id(IdError),
    Value(ValueError),
}

impl From<IdError> for Why {
    fn from(error: IdError) -> Self {
        Self::Id(error)
    }
}

impl From<ValueError> for Why {
    fn from(error: ValueError) -> Self {
        Self::Value(error)
    }
}

impl From<serde_json::Error> for Why {
    fn from(_: serde_json::Error) -> Self {
        Self::Undecodable
    }
}

/// What one stored item is: the one [`Decoded`] of `raw`, as the mapper
/// contract in the module doc requires.
///
/// It never fails and never drops: an item that cannot be read is an
/// [`Unreadable`] that keeps `raw` as it was and says why.
#[must_use]
pub fn decode(raw: &[u8]) -> Decoded {
    let unreadable = |why: UnreadableWhy| Decoded::Unreadable(Unreadable::new(raw.to_vec(), why));
    match read(raw) {
        Ok(Ok(entry)) => Decoded::Entry(entry),
        Ok(Err(error)) => unreadable(UnreadableWhy::Entry(error)),
        Err(Why::Undecodable) => unreadable(UnreadableWhy::Undecodable),
        Err(Why::Id(error)) => unreadable(UnreadableWhy::Id(error)),
        Err(Why::Value(error)) => unreadable(UnreadableWhy::Value(error)),
    }
}

fn read(raw: &[u8]) -> Result<Result<Entry, docnook_core::domain::EntryError>, Why> {
    let item: EntryIn = serde_json::from_slice(raw)?;
    if item.form != FORM {
        return Err(Why::Undecodable);
    }
    let document: DocumentId = item.document.parse()?;
    let actor = Actor::new(&item.actor)?;
    let at = Timestamp::from_unix_millis(item.at);
    let text = item.payload.get();
    let kind = match item.kind.as_str() {
        ADDED => {
            let p: AddedIn = serde_json::from_str(text)?;
            let file_name = p.file_name.as_deref().map(FileName::new).transpose()?;
            EntryKind::Added(Addition::new(
                ByteSize::new(p.size),
                MediaType::new(&p.media_type)?,
                file_name,
            ))
        }
        ORIGIN => EntryKind::Origin(match serde_json::from_str::<OriginIn>(text)? {
            OriginIn::Fetched { url, retrieved_at } => Origin::Fetched {
                url: FetchedUrl::new(&url)?,
                retrieved_at: Timestamp::from_unix_millis(retrieved_at),
            },
            OriginIn::Derived {
                from,
                tool_name,
                tool_version,
            } => Origin::Derived {
                from: from.parse()?,
                tool: Tool::new(&tool_name, &tool_version)?,
            },
            OriginIn::ByHand => Origin::ByHand,
        }),
        LINK_ADDED => EntryKind::LinkAdded(Uri::new(&serde_json::from_str::<UriIn>(text)?.uri)?),
        LINK_REMOVED => {
            EntryKind::LinkRemoved(Uri::new(&serde_json::from_str::<UriIn>(text)?.uri)?)
        }
        REMOVED => EntryKind::Removed(Reason::new(
            &serde_json::from_str::<RemovedIn>(text)?.reason,
        )?),
        SET_ASIDE => EntryKind::SetAside {
            actual: serde_json::from_str::<SetAsideIn>(text)?.actual.parse()?,
        },
        other => EntryKind::Unknown {
            kind: UnknownKind::new(other)?,
            payload: text.as_bytes().to_vec(),
        },
    };
    Ok(Entry::new(document, at, actor, kind))
}

// ---- what a place answered ----

/// What came back from a place, as an adapter saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The place answered with this HTTP status.
    Status(u16),
    /// The call did not finish in the time it was given.
    Timeout,
    /// The call did not reach the place, or the connection broke.
    Transport,
    /// The credentials the call needs were refused or could not be made, so
    /// that nothing was sent.
    CredentialsRefused,
    /// The call failed before it was sent or the answer cannot be read, and
    /// no status is known.
    Other,
}

/// What a place's answer means to an adapter. This is the one place that reads
/// a status; an adapter branches on these and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The call was done (a 2xx status).
    Ok,
    /// A condition of the call did not hold (412): the thing is not as the
    /// call said it had to be, or is there when it had to be absent.
    PreconditionFailed,
    /// What the call named is not there (404).
    NotFound,
    /// Another call conflicts with this one right now (409). The call was not
    /// done and may be made again.
    Conflict,
    /// The call failed, in this way.
    Failed(LocationErrorKind),
}

/// Whether a request that got `answer` may pass if it is made again, so that an
/// adapter whose requests are safe to repeat makes it again: a status that
/// [`reply`] says is a failure of kind `Unavailable` (the table there: a server
/// error, `429`, `408`). The statuses are listed in [`reply`] and nowhere else.
///
/// A timeout and a failure to reach the place are not retryable, though their
/// reply is `Unavailable` too: whether the request was applied is then not known,
/// and an adapter that wants to make it again anyway says so itself.
#[must_use]
pub fn retryable(answer: Answer) -> bool {
    matches!(answer, Answer::Status(_))
        && reply(answer) == Reply::Failed(LocationErrorKind::Unavailable)
}

/// What `answer` means.
///
/// | answer | reply |
/// |---|---|
/// | 2xx | [`Reply::Ok`] |
/// | 412 | [`Reply::PreconditionFailed`] |
/// | 404 | [`Reply::NotFound`] |
/// | 409 | [`Reply::Conflict`] |
/// | 401, 403, credentials refused | `Failed(Denied)` |
/// | 408, 429, 5xx, a timeout, a failure to reach the place | `Failed(Unavailable)` |
/// | any other | `Failed(Other)` |
#[must_use]
pub fn reply(answer: Answer) -> Reply {
    match answer {
        Answer::Status(200..=299) => Reply::Ok,
        Answer::Status(412) => Reply::PreconditionFailed,
        Answer::Status(404) => Reply::NotFound,
        Answer::Status(409) => Reply::Conflict,
        Answer::Status(401 | 403) | Answer::CredentialsRefused => {
            Reply::Failed(LocationErrorKind::Denied)
        }
        Answer::Status(408 | 429 | 500..=599) | Answer::Timeout | Answer::Transport => {
            Reply::Failed(LocationErrorKind::Unavailable)
        }
        Answer::Status(_) | Answer::Other => Reply::Failed(LocationErrorKind::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn at(ms: i64) -> Timestamp {
        Timestamp::from_unix_millis(ms)
    }

    fn actor() -> Actor {
        Actor::new("alice.bot-1").expect("valid actor")
    }

    fn entry(kind: EntryKind) -> Entry {
        Entry::new(id(1), at(1_700_000_000_123), actor(), kind).expect("well formed")
    }

    fn text(entry: &Entry) -> String {
        String::from_utf8(encode(entry).expect("written")).expect("utf-8")
    }

    fn unknown(kind: &str, payload: &str) -> EntryKind {
        EntryKind::Unknown {
            kind: UnknownKind::new(kind).expect("valid kind"),
            payload: payload.as_bytes().to_vec(),
        }
    }

    fn keys(prefix: &str) -> Keys {
        Keys::new(Prefix::new(prefix).expect("valid prefix"))
    }

    const HEX1: &str = "0101010101010101010101010101010101010101010101010101010101010101";

    fn all_kinds() -> Vec<EntryKind> {
        vec![
            EntryKind::Added(Addition::new(
                ByteSize::new(42),
                MediaType::new("application/pdf").expect("valid"),
                Some(FileName::new("a b.pdf").expect("valid")),
            )),
            EntryKind::Added(Addition::new(
                ByteSize::new(0),
                MediaType::new("text/plain").expect("valid"),
                None,
            )),
            EntryKind::Origin(Origin::Fetched {
                url: FetchedUrl::new("https://example.org/a?b=c").expect("valid"),
                retrieved_at: at(7),
            }),
            EntryKind::Origin(Origin::Derived {
                from: id(2),
                tool: Tool::new("pdftotext", "24.02").expect("valid"),
            }),
            EntryKind::Origin(Origin::ByHand),
            EntryKind::LinkAdded(Uri::new("urn:isbn:1").expect("valid")),
            EntryKind::LinkRemoved(Uri::new("urn:isbn:1").expect("valid")),
            EntryKind::Removed(Reason::new("a reason\nover two lines").expect("valid")),
            EntryKind::SetAside { actual: id(3) },
            unknown("future_kind", r#"{"a": [1,  2], "b":"é"}"#),
            unknown("future_scalar", "7"),
        ]
    }

    // ---- keys ----

    #[test]
    fn keys_are_made_from_the_prefix_and_the_id() {
        let k = keys("space-1/");
        assert_eq!(k.bytes(&id(1)), format!("space-1/bytes/{HEX1}"));
        assert_eq!(k.bytes_dir(), "space-1/bytes/");
        assert_eq!(k.entries_dir(), "space-1/entries/");
        assert_eq!(k.entries_of(&id(1)), format!("space-1/entries/{HEX1}/"));
        assert_eq!(
            k.aside(&id(1), &Version::new(b"\"ab\"".to_vec())),
            format!("space-1/aside/{HEX1}/22616222")
        );
        let stored = br#"{"x":1}"#;
        assert_eq!(
            k.entry(&id(1), stored),
            format!(
                "space-1/entries/{HEX1}/{}.json",
                hex::encode(Sha256::digest(stored))
            )
        );
        assert_eq!(keys("").bytes(&id(1)), format!("bytes/{HEX1}"));
    }

    #[test]
    fn the_same_entry_bytes_are_under_the_same_key() {
        let k = keys("");
        let bytes = encode(&entry(EntryKind::Origin(Origin::ByHand))).expect("written");
        assert_eq!(k.entry(&id(1), &bytes), k.entry(&id(1), &bytes));
        assert_ne!(k.entry(&id(1), &bytes), k.entry(&id(1), b"other"));
    }

    #[test]
    fn parse_gives_back_what_the_makers_made() {
        for prefix in ["", "a/", "a/b-c.d_e/"] {
            let k = keys(prefix);
            assert_eq!(k.parse(&k.bytes(&id(5))), KeyOf::Bytes(id(5)));
            assert_eq!(
                k.parse(&k.entry(&id(5), b"item")),
                KeyOf::Entry(id(5)),
                "{prefix}"
            );
            assert_eq!(
                k.parse(&k.aside(&id(5), &Version::new(b"v".to_vec()))),
                KeyOf::Aside(id(5))
            );
        }
    }

    #[test]
    fn parse_says_foreign_to_anything_else() {
        let k = keys("p/");
        for key in [
            "".to_owned(),
            "p/".to_owned(),
            "p/bytes".to_owned(),
            "p/bytes/".to_owned(),
            "p/bytes/abc".to_owned(),
            format!("p/bytes/{}", "AB".repeat(32)),
            format!("p/bytes/{HEX1}/more"),
            format!("p/entries/{HEX1}"),
            format!("p/entries/{HEX1}/"),
            format!("p/aside/{HEX1}/"),
            "p/entries/short/x.json".to_owned(),
            format!("q/bytes/{HEX1}"),
            format!("bytes/{HEX1}"),
            format!("p/other/{HEX1}"),
        ] {
            assert_eq!(k.parse(&key), KeyOf::Foreign, "{key}");
        }
        // The key of another space under a longer prefix is not this space's.
        assert_eq!(
            keys("a/").parse(&keys("a/b/").bytes(&id(1))),
            KeyOf::Foreign
        );
    }

    #[test]
    fn the_folder_of_one_document_is_not_the_folder_of_another() {
        let k = keys("");
        assert!(!k.entry(&id(2), b"x").starts_with(&k.entries_of(&id(1))));
        assert!(k.entry(&id(1), b"x").starts_with(&k.entries_of(&id(1))));
    }

    #[test]
    fn documents_counts_bytes_and_entries_once_and_nothing_else() {
        let k = keys("p/");
        let keys_found = [
            k.bytes(&id(2)),
            k.entry(&id(2), b"1"),
            k.entry(&id(2), b"2"),
            k.entry(&id(1), b"3"),
            k.aside(&id(9), &Version::new(b"v".to_vec())),
            "p/stray".to_owned(),
        ];
        assert_eq!(
            k.documents(keys_found.iter().map(String::as_str)),
            vec![id(1), id(2)]
        );
    }

    #[test]
    fn prefix_rules() {
        assert_eq!(Prefix::new("").expect("empty").as_str(), "");
        assert_eq!(Prefix::new("a/b/").expect("folders").as_str(), "a/b/");
        assert_eq!(Prefix::new("a"), Err(PrefixError::NotFolder));
        assert_eq!(Prefix::new("/a/"), Err(PrefixError::LeadingSlash));
        assert_eq!(Prefix::new("/"), Err(PrefixError::LeadingSlash));
        assert_eq!(Prefix::new("a//b/"), Err(PrefixError::BadFolder));
        assert_eq!(Prefix::new("a/../b/"), Err(PrefixError::BadFolder));
        assert_eq!(Prefix::new("./"), Err(PrefixError::BadFolder));
        assert_eq!(Prefix::new("a b/"), Err(PrefixError::Forbidden { at: 1 }));
        assert_eq!(Prefix::new("é/"), Err(PrefixError::Forbidden { at: 0 }));
        assert_eq!(
            Prefix::new(&format!("{}/", "a".repeat(512))),
            Err(PrefixError::TooLong { found: 513 })
        );
    }

    // ---- encode ----

    #[test]
    fn an_entry_is_written_with_its_fields_in_a_fixed_order() {
        let doc = format!("sha256:{HEX1}");
        let head =
            format!(r#"{{"form":1,"document":"{doc}","at":1700000000123,"actor":"alice.bot-1","#);
        let cases = [
            (
                all_kinds().remove(0),
                r#""kind":"added","payload":{"size":42,"media_type":"application/pdf","file_name":"a b.pdf"}}"#,
            ),
            (
                all_kinds().remove(1),
                r#""kind":"added","payload":{"size":0,"media_type":"text/plain","file_name":null}}"#,
            ),
            (
                all_kinds().remove(2),
                r#""kind":"origin","payload":{"type":"fetched","url":"https://example.org/a?b=c","retrieved_at":7}}"#,
            ),
            (
                all_kinds().remove(4),
                r#""kind":"origin","payload":{"type":"by_hand"}}"#,
            ),
            (
                all_kinds().remove(5),
                r#""kind":"link_added","payload":{"uri":"urn:isbn:1"}}"#,
            ),
            (
                all_kinds().remove(6),
                r#""kind":"link_removed","payload":{"uri":"urn:isbn:1"}}"#,
            ),
            (
                all_kinds().remove(7),
                r#""kind":"removed","payload":{"reason":"a reason\nover two lines"}}"#,
            ),
            (
                unknown("future_kind", r#"{"a": [1,  2]}"#),
                r#""kind":"future_kind","payload":{"a": [1,  2]}}"#,
            ),
        ];
        for (kind, tail) in cases {
            assert_eq!(text(&entry(kind)), format!("{head}{tail}"));
        }
        let derived = text(&entry(all_kinds().remove(3)));
        assert!(
            derived.ends_with(&format!(
                r#""kind":"origin","payload":{{"type":"derived","from":"sha256:{}","tool_name":"pdftotext","tool_version":"24.02"}}}}"#,
                "02".repeat(32)
            )),
            "{derived}"
        );
        let set_aside = text(&entry(EntryKind::SetAside { actual: id(3) }));
        assert!(
            set_aside.ends_with(&format!(
                r#""kind":"set_aside","payload":{{"actual":"sha256:{}"}}}}"#,
                "03".repeat(32)
            )),
            "{set_aside}"
        );
    }

    #[test]
    fn the_payload_of_an_unknown_entry_that_is_not_json_is_refused() {
        for payload in [
            &b"not json"[..],
            b"",
            b"{\"a\":",
            b"{} {}",
            b"\xff\xfe",
            b"{'a':1}",
        ] {
            let bad = entry(EntryKind::Unknown {
                kind: UnknownKind::new("future").expect("valid"),
                payload: payload.to_vec(),
            });
            assert!(
                matches!(encode(&bad), Err(EncodeError::PayloadNotJson { .. })),
                "{payload:?}"
            );
        }
    }

    #[test]
    fn an_unknown_entry_that_carries_a_known_name_is_refused() {
        for name in [ADDED, ORIGIN, LINK_ADDED, LINK_REMOVED, REMOVED, SET_ASIDE] {
            let bad = entry(unknown(name, "{}"));
            assert!(
                matches!(encode(&bad), Err(EncodeError::KnownKindName { .. })),
                "{name}"
            );
        }
    }

    #[test]
    fn a_value_that_is_valid_json_is_accepted_as_an_unknown_payload() {
        for payload in ["null", "true", "7", "\"s\"", "[]", "{}", " {\"a\":1}"] {
            let written = encode(&entry(unknown("future", payload)));
            assert!(written.is_ok(), "{payload}");
        }
    }

    // ---- decode ----

    #[test]
    fn every_kind_is_read_back_as_the_entry_that_was_written() {
        for kind in all_kinds() {
            let written = entry(kind);
            let stored = encode(&written).expect("written");
            assert_eq!(
                decode(&stored),
                Decoded::Entry(written.clone()),
                "{written:?}"
            );
            // And what is read is written the same again.
            let Decoded::Entry(read) = decode(&stored) else {
                unreachable!("asserted above");
            };
            assert_eq!(encode(&read).expect("written"), stored);
        }
    }

    #[test]
    fn a_known_kind_name_is_never_an_unknown_entry_set_aside_included() {
        let doc = format!("sha256:{HEX1}");
        let head = format!(r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","#);
        for (kind, good, bad) in [
            (
                ADDED,
                r#"{"size":1,"media_type":"a/b","file_name":null}"#,
                "[]",
            ),
            (ORIGIN, r#"{"type":"by_hand"}"#, r#"{"type":"nowhere"}"#),
            (LINK_ADDED, r#"{"uri":"a:b"}"#, r#"{"link":"a:b"}"#),
            (LINK_REMOVED, r#"{"uri":"a:b"}"#, "3"),
            (REMOVED, r#"{"reason":"r"}"#, r#"{"reason":1}"#),
            (
                SET_ASIDE,
                &format!(r#"{{"actual":"sha256:{}"}}"#, "07".repeat(32)),
                "null",
            ),
        ] {
            for (payload, readable) in [(good, true), (bad, false)] {
                let stored = format!(r#"{head}"kind":"{kind}","payload":{payload}}}"#);
                match decode(stored.as_bytes()) {
                    Decoded::Entry(read) => {
                        assert!(readable, "{kind} {payload}");
                        assert!(
                            !matches!(read.kind(), EntryKind::Unknown { .. }),
                            "{kind} {payload}"
                        );
                    }
                    Decoded::Unreadable(item) => {
                        assert!(!readable, "{kind} {payload}");
                        assert_eq!(item.raw(), stored.as_bytes());
                        assert_eq!(item.why(), &UnreadableWhy::Undecodable);
                    }
                }
            }
        }
        // An entry of the kind this version once kept as unknown is a known
        // one now.
        let stored = format!(
            r#"{head}"kind":"set_aside","payload":{{"actual":"sha256:{}"}}}}"#,
            "07".repeat(32)
        );
        assert!(matches!(
            decode(stored.as_bytes()),
            Decoded::Entry(read) if matches!(read.kind(), EntryKind::SetAside { .. })
        ));
    }

    #[test]
    fn the_payload_of_an_unknown_entry_is_kept_as_it_was_stored() {
        let doc = format!("sha256:{HEX1}");
        for payload in [r#"{"a" :  [1,2 ,3],"é":"é"}"#, "  7", r#"[ ]"#, r#""\n""#] {
            let stored = format!(
                r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","kind":"future","payload": {payload} }}"#
            );
            let Decoded::Entry(read) = decode(stored.as_bytes()) else {
                panic!("{payload} is readable");
            };
            let EntryKind::Unknown {
                kind,
                payload: kept,
            } = read.kind()
            else {
                panic!("{payload}: not an unknown entry");
            };
            assert_eq!(kind.as_str(), "future");
            assert_eq!(kept.as_slice(), payload.trim().as_bytes(), "{payload}");
        }
    }

    #[test]
    fn an_item_that_cannot_be_read_keeps_its_bytes_and_says_why() {
        let doc = format!("sha256:{HEX1}");
        let ok_tail = r#""kind":"origin","payload":{"type":"by_hand"}}"#;
        let cases: Vec<(Vec<u8>, UnreadableWhy)> = vec![
            (b"not json".to_vec(), UnreadableWhy::Undecodable),
            (b"".to_vec(), UnreadableWhy::Undecodable),
            (b"\xff\xfe\x00".to_vec(), UnreadableWhy::Undecodable),
            (b"[]".to_vec(), UnreadableWhy::Undecodable),
            (
                format!(r#"{{"form":1,"document":"{doc}","at":1"#).into_bytes(),
                UnreadableWhy::Undecodable,
            ),
            (
                format!(r#"{{"form":2,"document":"{doc}","at":1,"actor":"a",{ok_tail}"#)
                    .into_bytes(),
                UnreadableWhy::Undecodable,
            ),
            (
                format!(r#"{{"document":"{doc}","at":1,"actor":"a",{ok_tail}"#).into_bytes(),
                UnreadableWhy::Undecodable,
            ),
            (
                format!(
                    r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","extra":0,{ok_tail}"#
                )
                .into_bytes(),
                UnreadableWhy::Undecodable,
            ),
            (
                format!(r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","kind":"x"}}"#)
                    .into_bytes(),
                UnreadableWhy::Undecodable,
            ),
            (
                format!(r#"{{"form":1,"document":"{doc}","at":1.5,"actor":"a",{ok_tail}"#)
                    .into_bytes(),
                UnreadableWhy::Undecodable,
            ),
            (
                format!(r#"{{"form":1,"document":"sha256:12","at":1,"actor":"a",{ok_tail}"#)
                    .into_bytes(),
                UnreadableWhy::Id(IdError::WrongLength { found: 2 }),
            ),
            (
                format!(r#"{{"form":1,"document":"{doc}","at":1,"actor":"",{ok_tail}"#)
                    .into_bytes(),
                UnreadableWhy::Value(ValueError::Empty {
                    what: docnook_core::domain::ValueName::Actor,
                }),
            ),
            (
                format!(r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","kind":"","payload":1}}"#)
                    .into_bytes(),
                UnreadableWhy::Value(ValueError::Empty {
                    what: docnook_core::domain::ValueName::UnknownKind,
                }),
            ),
            (
                format!(
                    r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","kind":"added","payload":{{"size":1,"media_type":"nope","file_name":null}}}}"#
                )
                .into_bytes(),
                UnreadableWhy::Value(ValueError::Malformed {
                    what: docnook_core::domain::ValueName::MediaType,
                    expected: "`type/subtype` with one `/` and no parameters",
                }),
            ),
            (
                format!(
                    r#"{{"form":1,"document":"{doc}","at":1,"actor":"a","kind":"origin","payload":{{"type":"derived","from":"{doc}","tool_name":"t","tool_version":"1"}}}}"#
                )
                .into_bytes(),
                UnreadableWhy::Entry(docnook_core::domain::EntryError::DerivedFromSelf),
            ),
        ];
        for (raw, why) in cases {
            let Decoded::Unreadable(item) = decode(&raw) else {
                panic!("{} is not readable", String::from_utf8_lossy(&raw));
            };
            assert_eq!(item.raw(), raw.as_slice(), "the bytes as stored");
            assert_eq!(item.why(), &why, "{}", String::from_utf8_lossy(&raw));
        }
    }

    // ---- reply ----

    #[test]
    fn a_status_means_what_the_table_says() {
        use LocationErrorKind::{Denied, Other, Unavailable};
        for (status, expected) in [
            (200, Reply::Ok),
            (204, Reply::Ok),
            (299, Reply::Ok),
            (412, Reply::PreconditionFailed),
            (404, Reply::NotFound),
            (409, Reply::Conflict),
            (401, Reply::Failed(Denied)),
            (403, Reply::Failed(Denied)),
            (408, Reply::Failed(Unavailable)),
            (429, Reply::Failed(Unavailable)),
            (500, Reply::Failed(Unavailable)),
            (503, Reply::Failed(Unavailable)),
            (599, Reply::Failed(Unavailable)),
            (400, Reply::Failed(Other)),
            (301, Reply::Failed(Other)),
            (416, Reply::Failed(Other)),
            (501, Reply::Failed(Unavailable)),
            (100, Reply::Failed(Other)),
        ] {
            assert_eq!(reply(Answer::Status(status)), expected, "{status}");
        }
    }

    #[test]
    fn no_status_means_unavailable_or_other() {
        assert_eq!(
            reply(Answer::Timeout),
            Reply::Failed(LocationErrorKind::Unavailable)
        );
        assert_eq!(
            reply(Answer::Transport),
            Reply::Failed(LocationErrorKind::Unavailable)
        );
        assert_eq!(
            reply(Answer::Other),
            Reply::Failed(LocationErrorKind::Other)
        );
    }

    #[test]
    fn credentials_that_were_refused_are_denied() {
        assert_eq!(
            reply(Answer::CredentialsRefused),
            Reply::Failed(LocationErrorKind::Denied)
        );
        assert!(!retryable(Answer::CredentialsRefused));
    }

    #[test]
    fn a_status_may_pass_exactly_when_its_reply_is_unavailable() {
        // Whatever `reply` says of a status decides it: no list of statuses here.
        for status in 0..=999 {
            let answer = Answer::Status(status);
            assert_eq!(
                retryable(answer),
                reply(answer) == Reply::Failed(LocationErrorKind::Unavailable),
                "{status}"
            );
        }
        // The ones that matter, read from the reply table above and not from a list.
        assert!(retryable(Answer::Status(503)));
        assert!(!retryable(Answer::Status(404)));
        assert!(!retryable(Answer::Status(412)));
        assert!(!retryable(Answer::Status(409)));
    }

    #[test]
    fn a_timeout_and_a_failure_to_reach_the_place_do_not_pass_by_being_made_again() {
        for answer in [Answer::Timeout, Answer::Transport, Answer::Other] {
            assert!(!retryable(answer), "{answer:?}");
        }
        // Though what they mean is that the place was unavailable.
        assert_eq!(
            reply(Answer::Timeout),
            Reply::Failed(LocationErrorKind::Unavailable)
        );
    }
}
