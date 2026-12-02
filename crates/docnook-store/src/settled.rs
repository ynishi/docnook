//! What a call to a place came to when it did not do what the adapter asked,
//! shared by every adapter whatever the protocol it speaks.
//!
//! A [`Settled`] holds the [`Reply`] that [`form::reply`] made of the answer
//! (the one place a status is read) and the place's own error as the source, so
//! that an adapter branches on the [`Reply`] and, when it does not branch,
//! turns the whole into a [`LocationError`] whose kind the reply decided.

use std::error::Error;

use docnook_core::app::{LocationError, LocationErrorKind};
use thiserror::Error;

use crate::form::{self, Answer, Reply};

/// How many rounds a loop over several requests makes before it gives up and
/// reports the place as unavailable, when a round ends because another call
/// conflicted or because the name changed under it. It bounds exactly these
/// loops:
///
/// - the set-aside of the S3 adapter (a conflict on the copy or on the delete);
/// - the read of bytes of the GCS adapter (the name changed between the
///   metadata and the media);
/// - the set-aside of the GCS adapter (a conflict, or the name changed under
///   the rewrite or the delete).
///
/// It does not bound the retry of a conflict in `put_new` of the S3 and GCS
/// adapters (the write of `create_bytes` and of `append`): that retries a
/// conflict once, and a second conflict is reported.
pub(crate) const ROUNDS: usize = 3;

/// An answer that is missing a part the adapter needs.
#[derive(Debug, Error)]
#[error("the answer has no {what}")]
struct Missing {
    what: &'static str,
}

/// A call that did not do what the adapter asked, with what it came to.
#[derive(Debug)]
pub(crate) struct Settled {
    reply: Reply,
    source: Box<dyn Error + Send + Sync>,
}

impl Settled {
    /// What `answer` meant, with `source` as the place's own error. A status
    /// that says the call was done, on a call that is still a failure (its
    /// answer could not be read), is `Failed(Other)`.
    pub(crate) fn answered(answer: Answer, source: impl Error + Send + Sync + 'static) -> Self {
        let reply = match form::reply(answer) {
            Reply::Ok => Reply::Failed(LocationErrorKind::Other),
            reply => reply,
        };
        Self {
            reply,
            source: Box::new(source),
        }
    }

    /// What the answer means. Never [`Reply::Ok`]: a call that was done is not
    /// a [`Settled`].
    pub(crate) fn reply(&self) -> Reply {
        self.reply
    }

    /// The call failed in a way the adapter does not branch on.
    pub(crate) fn into_error(self) -> LocationError {
        let kind = match self.reply {
            Reply::Failed(kind) => kind,
            // Another call conflicts right now: the same call may succeed later.
            Reply::Conflict => LocationErrorKind::Unavailable,
            Reply::Ok | Reply::NotFound | Reply::PreconditionFailed => LocationErrorKind::Other,
        };
        LocationError::new(kind, self.source)
    }

    /// A failure of the given kind that no status says.
    pub(crate) fn failed(
        kind: LocationErrorKind,
        source: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            reply: Reply::Failed(kind),
            source: Box::new(source),
        }
    }

    /// The answer lacks something it has to have.
    pub(crate) fn missing(what: &'static str) -> Self {
        Self::failed(LocationErrorKind::Other, Missing { what })
    }
}
