//! [`MemoryLocation`]: a [`Location`] that keeps everything in memory.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use bytes::Bytes;
use thiserror::Error;

use crate::app::{Created, Location, LocationError, LocationErrorKind};
use crate::domain::{Decoded, DocumentId, Entry};

/// A stand-in for a place that stores bytes and entries. Nothing in it outlives
/// the process, and it is not a production location.
///
/// It keeps the bytes of each document and its entries as [`Decoded`] values,
/// so there is no stored form to translate: the mapper contract in the
/// [`domain`](crate::domain) module doc holds because an entry is handed back
/// as it was given. It keeps the rules of the [`Location`] port, including
/// that bytes under an id are never replaced and that deleting bytes that are
/// not there succeeds.
///
/// One lock guards all of it, and it is never held across an await: a method
/// takes it, does its work and lets go before it returns. That is why a
/// blocking mutex is enough, and why the lock is no hazard to a runtime. A
/// lock poisoned by a panic is reported as a [`LocationError`] of kind
/// [`Other`](LocationErrorKind::Other).
#[derive(Debug, Default)]
pub struct MemoryLocation {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    bytes: BTreeMap<DocumentId, Bytes>,
    items: BTreeMap<DocumentId, Vec<Decoded>>,
}

#[derive(Debug, Error)]
#[error("the lock of the memory location was poisoned by a panic")]
struct Poisoned;

impl MemoryLocation {
    /// An empty location.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> Result<MutexGuard<'_, State>, LocationError> {
        self.state
            .lock()
            .map_err(|_| LocationError::new(LocationErrorKind::Other, Poisoned))
    }
}

impl Location for MemoryLocation {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        let mut state = self.state()?;
        if state.bytes.contains_key(id) {
            Ok(Created::AlreadyExists)
        } else {
            state.bytes.insert(id.clone(), bytes);
            Ok(Created::Created)
        }
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Bytes>, LocationError> {
        Ok(self.state()?.bytes.get(id).cloned())
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        self.state()?.bytes.remove(id);
        Ok(())
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        self.state()?
            .items
            .entry(entry.document().clone())
            .or_default()
            .push(Decoded::Entry(entry.clone()));
        Ok(())
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        Ok(self.state()?.items.get(id).cloned().unwrap_or_default())
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        let state = self.state()?;
        Ok(state
            .bytes
            .keys()
            .chain(state.items.keys())
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Actor, Addition, ByteSize, EntryKind, MediaType, Timestamp};

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn entry(document: u8, ms: i64) -> Entry {
        Entry::new(
            id(document),
            Timestamp::from_unix_millis(ms),
            Actor::new("a").expect("valid actor"),
            EntryKind::Added(Addition::new(
                ByteSize::new(1),
                MediaType::new("text/plain").expect("valid media type"),
                None,
            )),
        )
        .expect("well formed")
    }

    #[tokio::test]
    async fn creating_bytes_under_an_id_that_has_some_changes_nothing() {
        let location = MemoryLocation::new();
        assert_eq!(
            location
                .create_bytes(&id(1), Bytes::from_static(b"first"))
                .await
                .expect("created"),
            Created::Created
        );
        assert_eq!(
            location
                .create_bytes(&id(1), Bytes::from_static(b"second"))
                .await
                .expect("answered"),
            Created::AlreadyExists
        );
        assert_eq!(
            location.bytes(&id(1)).await.expect("read"),
            Some(Bytes::from_static(b"first"))
        );
    }

    #[tokio::test]
    async fn deleting_bytes_that_are_not_there_succeeds() {
        let location = MemoryLocation::new();
        location.delete_bytes(&id(1)).await.expect("nothing to do");
        location
            .create_bytes(&id(1), Bytes::from_static(b"x"))
            .await
            .expect("created");
        location.delete_bytes(&id(1)).await.expect("deleted");
        assert_eq!(location.bytes(&id(1)).await.expect("read"), None);
        location.delete_bytes(&id(1)).await.expect("nothing to do");
    }

    #[tokio::test]
    async fn entries_returns_everything_appended_for_the_document() {
        let location = MemoryLocation::new();
        let first = entry(1, 1);
        let second = entry(1, 2);
        location.append(&first).await.expect("appended");
        location.append(&entry(2, 3)).await.expect("appended");
        location.append(&second).await.expect("appended");
        assert_eq!(
            location.entries(&id(1)).await.expect("read"),
            vec![Decoded::Entry(first), Decoded::Entry(second)]
        );
        assert!(location.entries(&id(3)).await.expect("read").is_empty());
    }
}
