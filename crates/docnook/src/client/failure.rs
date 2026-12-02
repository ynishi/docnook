//! What can go wrong between a client and the server: [`Failure`], a sum that covers every
//! answer the server's table makes and every way the exchange itself can fail.

use std::error::Error;
use std::time::Duration;

use docnook_core::api::{ErrorCodeDto, ErrorDto, FetchedDto};
use docnook_core::domain::DocumentId;
use thiserror::Error;

/// Which of the two answers of status 409 it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    /// The bytes stored under the id do not hash to it (code `corrupt`).
    Corrupt,
    /// The document is not stored, so a link cannot be made (code `not_stored`).
    NotStored,
}

/// A failure of the exchange itself, in a type of this crate: the type of the library that
/// made the request is not part of this crate's interface. The source is kept for the one
/// who asks for the chain.
#[derive(Debug, Error)]
#[error("{what}")]
pub struct TransportError {
    what: &'static str,
    #[source]
    source: Option<Box<dyn Error + Send + Sync>>,
}

impl TransportError {
    /// A failure with nothing behind it.
    pub(crate) fn new(what: &'static str) -> Self {
        Self { what, source: None }
    }

    /// A failure of the library that makes the request.
    pub(crate) fn caused_by(
        what: &'static str,
        source: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            what,
            source: Some(Box::new(source)),
        }
    }
}

/// An answer of the server that is not in a shape this client reads.
#[derive(Debug, Error)]
#[error("{what}")]
pub struct DecodeError {
    what: &'static str,
    #[source]
    source: Option<Box<dyn Error + Send + Sync>>,
}

impl DecodeError {
    /// A shape that is wrong in a way that has no error of its own.
    pub(crate) fn new(what: &'static str) -> Self {
        Self { what, source: None }
    }

    /// A shape that a library refused.
    pub(crate) fn caused_by(
        what: &'static str,
        source: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            what,
            source: Some(Box::new(source)),
        }
    }
}

/// Why a call to the server did not give its result.
///
/// [`reply`](super::reply) makes every variant but the ones of the exchange itself
/// (`Integrity`, `Connect`, `TimedOut`), from the `code` of the answer's body and, for a get,
/// the `kind` of its body; it does not look at the status to tell two codes apart, and it
/// keeps no table of which code goes with which status (the server's `status` module has
/// the only one). A code this version does not know is [`Failure::Unknown`], whatever the
/// status.
///
/// What a failure means to a person who runs a command is decided in one place, the
/// mapping to an exit code in the binary's `exit` module.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Failure {
    /// The server does not know the token (401).
    #[error("the server does not accept the token")]
    Unauthorized,
    /// The token may not delete (403).
    #[error("the token is not allowed to delete or set aside")]
    Forbidden,
    /// The server refused what was asked as wrong: a value the server's rules do not take, or
    /// a document derived from itself. The message says which.
    #[error("the server refused the request: {message}")]
    Rejected {
        /// The code the server gave.
        code: ErrorCodeDto,
        /// The sentence the server gave.
        message: String,
    },
    /// The server found that the bytes did not match what the client said of them (their
    /// hash or their size). The client made both from the bytes it sent, so this is a fault in
    /// the client or damage on the way.
    #[error("the server received other bytes than were sent: {message}")]
    Mismatch {
        /// The code the server gave.
        code: ErrorCodeDto,
        /// The sentence the server gave.
        message: String,
    },
    /// The document is larger than the server takes (413).
    #[error("the document is larger than this server takes")]
    TooLarge,
    /// The server has no such route or does not take the method there: the address, or the
    /// version of the server, is wrong.
    #[error(
        "the server has no such path ({code}); check the address and the version of the server"
    )]
    NoRoute {
        /// The code the server gave.
        code: ErrorCodeDto,
    },
    /// The record does not say the document is stored, and it was not removed (404).
    #[error("the document is not stored")]
    NotStored(Box<FetchedDto>),
    /// The document was removed (410).
    #[error("the document was removed")]
    Removed(Box<FetchedDto>),
    /// The record says the document is stored and the bytes are missing or corrupt (500). A
    /// verify says which, and sets the corrupt ones aside.
    #[error("the stored bytes of the document are missing or damaged")]
    Damaged(Box<FetchedDto>),
    /// The bytes under the id are corrupt, or a link was asked on a document that is not
    /// stored (409).
    #[error("{message}")]
    Conflict {
        /// Which of the two.
        kind: ConflictKind,
        /// The sentence the server gave.
        message: String,
    },
    /// The storage refused the server's call (502).
    #[error("the server's storage refused the call")]
    StoreDenied,
    /// The bytes read back after a write were not intact (502). Nothing was recorded; add
    /// again.
    #[error("the bytes read back after the write were not intact; add again")]
    ReadBack,
    /// The server failed (500).
    #[error("the server failed")]
    Internal,
    /// An answer whose code this version does not know, or that has no code (a proxy's
    /// page, for one).
    #[error("the server answered with status {status} and a code this client does not know (`{}`): {}", .error.code, .error.message)]
    Unknown {
        /// The status of the answer.
        status: u16,
        /// What it said, or the nearest of it: with no code when the body is not an error
        /// of the server.
        error: ErrorDto,
    },
    /// The server cannot take the call now (503): the storage is unavailable, the server
    /// holds as much as it may, or the call ran out of time.
    #[error("the server cannot take this now ({code}); try again{}", retry_hint(*.retry_after))]
    Unavailable {
        /// The code the server gave.
        code: ErrorCodeDto,
        /// How long the server said to wait, when it said.
        retry_after: Option<Duration>,
    },
    /// The bytes received do not hash to the id that was asked for: they were changed on the
    /// way, after the server had checked them.
    #[error("the bytes received hash to {actual}, not to {expected}")]
    Integrity {
        /// The id that was asked for.
        expected: DocumentId,
        /// The id the bytes hash to.
        actual: DocumentId,
    },
    /// The server answered with a redirect, which is not followed (the token would go with
    /// it).
    #[error("the server answered with a redirect, which is not followed; check the address")]
    Redirected,
    /// The exchange could not be made or did not finish: the name does not resolve, the
    /// connection is refused or drops.
    #[error("cannot reach the server")]
    Connect(#[source] TransportError),
    /// The server did not answer in time.
    #[error("the server did not answer in time")]
    TimedOut(#[source] TransportError),
    /// The answer is not in a shape this client reads, or a request body could not be
    /// written in the shape the server reads.
    #[error("the answer of the server cannot be read")]
    Decode(#[source] DecodeError),
}

fn retry_hint(after: Option<Duration>) -> String {
    match after {
        Some(wait) => format!(" (the server says to wait {} s)", wait.as_secs()),
        None => String::new(),
    }
}
