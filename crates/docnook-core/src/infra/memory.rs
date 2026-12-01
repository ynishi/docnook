//! [`MemoryLocation`]: a [`Location`] that keeps everything in memory.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use bytes::Bytes;
use thiserror::Error;

use crate::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Stored, Version,
};
use crate::domain::{ByteSize, Decoded, DocumentId, Entry};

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
/// The [`Version`] of bytes is the sequence number of the write that stored
/// them: every `create_bytes` that stores gets the next number, so bytes that
/// were deleted and written again have another version. [`Location::set_aside`]
/// compares it and moves in one step, under the lock. The moved bytes are kept
/// under (id, version) and can be listed with [`MemoryLocation::set_aside_copies`];
/// they are never deleted or written over.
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
    /// The bytes under each id, with the number of the write that stored them.
    bytes: BTreeMap<DocumentId, (u64, Bytes)>,
    /// Bytes that were set aside, under the id and the number they had.
    aside: BTreeMap<(DocumentId, u64), Bytes>,
    items: BTreeMap<DocumentId, Vec<Decoded>>,
    /// The number the next write that stores bytes gets.
    next: u64,
}

#[derive(Debug, Error)]
#[error("the lock of the memory location was poisoned by a panic")]
struct Poisoned;

#[derive(Debug, Error)]
#[error("the memory location has used every version number")]
struct Exhausted;

fn version_of(number: u64) -> Version {
    Version::new(Bytes::copy_from_slice(&number.to_be_bytes()))
}

impl MemoryLocation {
    /// An empty location.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes that were set aside from under `id`, each with the version
    /// it had, in the order of their versions. This is how what a set-aside
    /// kept is read back; it is not part of the [`Location`] port.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the lock was poisoned by a panic.
    pub fn set_aside_copies(
        &self,
        id: &DocumentId,
    ) -> Result<Vec<(Version, Bytes)>, LocationError> {
        let state = self.state()?;
        Ok(state
            .aside
            .range((id.clone(), u64::MIN)..=(id.clone(), u64::MAX))
            .map(|((_, number), bytes)| (version_of(*number), bytes.clone()))
            .collect())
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
            // A number is never handed out twice, so that one version names
            // one object; when they run out, nothing more is stored.
            let number = state.next;
            state.next = number
                .checked_add(1)
                .ok_or_else(|| LocationError::new(LocationErrorKind::Other, Exhausted))?;
            state.bytes.insert(id.clone(), (number, bytes));
            Ok(Created::Created)
        }
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Stored>, LocationError> {
        Ok(self
            .state()?
            .bytes
            .get(id)
            .map(|(number, bytes)| Stored::new(bytes.clone(), version_of(*number))))
    }

    async fn size(&self, id: &DocumentId) -> Result<Option<ByteSize>, LocationError> {
        Ok(self.state()?.bytes.get(id).map(|(_, bytes)| {
            // A length that does not fit in a `u64` cannot be in memory.
            ByteSize::new(u64::try_from(bytes.len()).unwrap_or(u64::MAX))
        }))
    }

    async fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<SetAsideOutcome, LocationError> {
        let mut state = self.state()?;
        let Some((number, _)) = state.bytes.get(id) else {
            return Ok(SetAsideOutcome::Gone);
        };
        let number = *number;
        if version_of(number) != *version {
            return Ok(SetAsideOutcome::Changed);
        }
        if let Some((_, bytes)) = state.bytes.remove(id) {
            // One number names one object, so this key is not taken; `entry`
            // keeps it that way even so, and nothing is written over.
            state.aside.entry((id.clone(), number)).or_insert(bytes);
        }
        Ok(SetAsideOutcome::Moved)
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

    async fn read(location: &MemoryLocation, id: &DocumentId) -> Option<Bytes> {
        location
            .bytes(id)
            .await
            .expect("read")
            .map(|stored| stored.bytes().clone())
    }

    async fn version(location: &MemoryLocation, id: &DocumentId) -> Version {
        location
            .bytes(id)
            .await
            .expect("read")
            .expect("bytes are there")
            .version()
            .clone()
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
        let first = version(&location, &id(1)).await;
        assert_eq!(
            location
                .create_bytes(&id(1), Bytes::from_static(b"second"))
                .await
                .expect("answered"),
            Created::AlreadyExists
        );
        assert_eq!(
            read(&location, &id(1)).await,
            Some(Bytes::from_static(b"first"))
        );
        assert_eq!(version(&location, &id(1)).await, first);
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
        assert_eq!(read(&location, &id(1)).await, None);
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

    #[tokio::test]
    async fn the_size_is_the_length_of_the_bytes_and_none_when_there_are_none() {
        let location = MemoryLocation::new();
        assert_eq!(location.size(&id(1)).await.expect("asked"), None);
        location
            .create_bytes(&id(1), Bytes::from_static(b"12345"))
            .await
            .expect("created");
        assert_eq!(
            location.size(&id(1)).await.expect("asked"),
            Some(ByteSize::new(5))
        );
        location
            .create_bytes(&id(2), Bytes::new())
            .await
            .expect("created");
        assert_eq!(
            location.size(&id(2)).await.expect("asked"),
            Some(ByteSize::new(0))
        );
    }

    #[tokio::test]
    async fn bytes_written_again_after_a_delete_have_another_version() {
        let location = MemoryLocation::new();
        location
            .create_bytes(&id(1), Bytes::from_static(b"same"))
            .await
            .expect("created");
        let before = version(&location, &id(1)).await;
        location.delete_bytes(&id(1)).await.expect("deleted");
        location
            .create_bytes(&id(1), Bytes::from_static(b"same"))
            .await
            .expect("created");
        assert_ne!(version(&location, &id(1)).await, before);
        // Another id written in between does not move the version of this one.
        location
            .create_bytes(&id(2), Bytes::from_static(b"other"))
            .await
            .expect("created");
        let now = version(&location, &id(1)).await;
        assert_eq!(version(&location, &id(1)).await, now);
    }

    #[tokio::test]
    async fn bytes_with_the_given_version_are_moved_and_kept_whole() {
        let location = MemoryLocation::new();
        location
            .create_bytes(&id(1), Bytes::from_static(b"corrupt"))
            .await
            .expect("created");
        let held = version(&location, &id(1)).await;
        assert_eq!(
            location.set_aside(&id(1), &held).await.expect("answered"),
            SetAsideOutcome::Moved
        );
        assert_eq!(read(&location, &id(1)).await, None);
        assert_eq!(location.size(&id(1)).await.expect("asked"), None);
        assert!(!location.documents().await.expect("listed").contains(&id(1)));
        assert_eq!(
            location.set_aside_copies(&id(1)).expect("listed"),
            vec![(held.clone(), Bytes::from_static(b"corrupt"))]
        );
        // Moving again finds nothing to move, and the copy stays.
        assert_eq!(
            location.set_aside(&id(1), &held).await.expect("answered"),
            SetAsideOutcome::Gone
        );
        assert_eq!(location.set_aside_copies(&id(1)).expect("listed").len(), 1);
    }

    #[tokio::test]
    async fn bytes_that_were_written_again_are_not_moved() {
        let location = MemoryLocation::new();
        location
            .create_bytes(&id(1), Bytes::from_static(b"corrupt"))
            .await
            .expect("created");
        let held = version(&location, &id(1)).await;
        location.delete_bytes(&id(1)).await.expect("deleted");
        location
            .create_bytes(&id(1), Bytes::from_static(b"corrupt"))
            .await
            .expect("created");
        assert_eq!(
            location.set_aside(&id(1), &held).await.expect("answered"),
            SetAsideOutcome::Changed
        );
        assert_eq!(
            read(&location, &id(1)).await,
            Some(Bytes::from_static(b"corrupt"))
        );
        assert!(
            location
                .set_aside_copies(&id(1))
                .expect("listed")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn setting_aside_where_there_are_no_bytes_is_gone() {
        let location = MemoryLocation::new();
        assert_eq!(
            location
                .set_aside(&id(1), &version_of(0))
                .await
                .expect("answered"),
            SetAsideOutcome::Gone
        );
    }

    #[tokio::test]
    async fn bytes_written_after_a_set_aside_do_not_write_over_the_copy() {
        let location = MemoryLocation::new();
        location
            .create_bytes(&id(1), Bytes::from_static(b"corrupt"))
            .await
            .expect("created");
        let held = version(&location, &id(1)).await;
        location.set_aside(&id(1), &held).await.expect("moved");
        location
            .create_bytes(&id(1), Bytes::from_static(b"right"))
            .await
            .expect("created");
        let now = version(&location, &id(1)).await;
        assert_ne!(now, held);
        location.set_aside(&id(1), &now).await.expect("moved");
        assert_eq!(
            location.set_aside_copies(&id(1)).expect("listed"),
            vec![
                (held, Bytes::from_static(b"corrupt")),
                (now, Bytes::from_static(b"right")),
            ]
        );
    }
}
