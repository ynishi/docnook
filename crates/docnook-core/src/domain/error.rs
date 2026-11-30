//! The errors of the domain. Their meaning and the way to fix each one are
//! written in the "Errors" section of the [`domain`](super) module doc.

use std::fmt;

use thiserror::Error;

use super::value::Timestamp;

/// Text that is not the form of a document id or reference.
///
/// The checks run in the order prefix, length, digits, and the first one that
/// fails is the error returned, so an input that breaks two rules reports the
/// earlier one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Error)]
pub enum IdError {
    /// The text does not start with the prefix of the form.
    #[error("the text does not start with `{expected}`")]
    MissingPrefix {
        /// The prefix the form starts with.
        expected: &'static str,
    },
    /// The part after the prefix is not 64 bytes long.
    #[error("expected 64 hex digits after the prefix, found {found} bytes")]
    WrongLength {
        /// The number of bytes after the prefix.
        found: usize,
    },
    /// A byte of the digest part is not one of `0-9a-f`.
    #[error("the byte at position {at} is not a lowercase hex digit")]
    NotLowerHex {
        /// Byte position of the first such byte in the whole text.
        at: usize,
    },
}

/// Which value a [`ValueError`] is about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ValueName {
    /// An [`Actor`](super::Actor).
    Actor,
    /// A [`Uri`](super::Uri).
    Uri,
    /// A [`FetchedUrl`](super::FetchedUrl).
    FetchedUrl,
    /// A [`MediaType`](super::MediaType).
    MediaType,
    /// A [`FileName`](super::FileName).
    FileName,
    /// The name of a [`Tool`](super::Tool).
    ToolName,
    /// The version of a [`Tool`](super::Tool).
    ToolVersion,
    /// A [`Reason`](super::Reason).
    Reason,
    /// An [`UnknownKind`](super::UnknownKind).
    UnknownKind,
}

impl fmt::Display for ValueName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Actor => "actor",
            Self::Uri => "URI",
            Self::FetchedUrl => "fetched URL",
            Self::MediaType => "media type",
            Self::FileName => "file name",
            Self::ToolName => "tool name",
            Self::ToolVersion => "tool version",
            Self::Reason => "reason",
            Self::UnknownKind => "unknown kind",
        };
        f.write_str(name)
    }
}

/// A value that does not satisfy the rules of its type.
///
/// A constructor that checks several rules runs them in the order empty,
/// length, characters, shape and returns the error of the first one that fails.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Error)]
pub enum ValueError {
    /// The value is empty.
    #[error("the {what} is empty")]
    Empty {
        /// The value the error is about.
        what: ValueName,
    },
    /// The value is longer than its type allows.
    #[error("the {what} is {found} bytes long, the limit is {max}")]
    TooLong {
        /// The value the error is about.
        what: ValueName,
        /// The limit, in bytes.
        max: usize,
        /// The length found, in bytes.
        found: usize,
    },
    /// The value contains a character its type does not allow.
    #[error("the {what} has a character that is not allowed at byte {at}")]
    Forbidden {
        /// The value the error is about.
        what: ValueName,
        /// Byte position of the first such character in the value.
        at: usize,
    },
    /// Every character is allowed, but they are not put together as the type
    /// requires.
    #[error("the {what} is malformed, expected {expected}")]
    Malformed {
        /// The value the error is about.
        what: ValueName,
        /// What the shape has to be.
        expected: &'static str,
    },
}

/// No time can be made that comes after what was read.
///
/// See [`Record::next_at`](super::Record::next_at).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Error)]
pub enum TimeError {
    /// The last entry read is at the largest time a [`Timestamp`](super::Timestamp)
    /// holds, so nothing can be written after it. The writer's clock or a stored
    /// entry's time is wrong; fix the source of that time.
    #[error("no time after {} ms can be made", .last.unix_millis())]
    Exhausted {
        /// The time of the last entry read.
        last: Timestamp,
    },
}

/// An entry that cannot be made from the values given.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Error)]
pub enum EntryError {
    /// A derived origin names the entry's own document as its source.
    #[error("a document cannot be derived from itself")]
    DerivedFromSelf,
}
