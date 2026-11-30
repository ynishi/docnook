//! [`BlockingDigester`]: hashing on a thread where blocking is allowed.

use bytes::Bytes;

use crate::app::{DigestError, Digester};
use crate::domain::DocumentId;

/// Computes [`DocumentId::digest`] on a thread of the tokio runtime that is set
/// aside for blocking work, so that hashing a large body does not hold up the
/// tasks that share the runtime.
///
/// It must be called from within a tokio runtime. If the computation panics,
/// the panic is carried on to the caller as it was. If it is cancelled, which
/// happens when the runtime shuts down before it ran, the answer is a
/// [`DigestError`].
#[derive(Clone, Copy, Debug, Default)]
pub struct BlockingDigester;

impl Digester for BlockingDigester {
    async fn digest(&self, bytes: Bytes) -> Result<DocumentId, DigestError> {
        match tokio::task::spawn_blocking(move || DocumentId::digest(&bytes)).await {
            Ok(id) => Ok(id),
            Err(error) => match error.try_into_panic() {
                Ok(panic) => std::panic::resume_unwind(panic),
                Err(error) => Err(DigestError::new(error)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn it_returns_the_digest_of_the_bytes() {
        let bytes = Bytes::from_static(b"abc");
        assert_eq!(
            BlockingDigester.digest(bytes).await.expect("computed"),
            DocumentId::digest(b"abc")
        );
    }
}
