//! [`AwsS3Location`]: a [`Location`] over a bucket of Amazon S3 or of a place
//! that keeps S3's conditional requests.
//!
//! The adapter leaves every guarantee of the port to the place's conditional
//! requests: none of the guarantees needs a lock, so any number of processes
//! can write to the same prefix (G1). The keys and the form of what is stored
//! are those of [`crate::form`].
//!
//! # Construction condition
//!
//! The bucket keeps no earlier versions: [`AwsS3Location::connect`] asks the
//! place for the versioning state of the bucket and refuses
//! [`ConnectError::VersionsKept`] when versioning is enabled or suspended. A
//! bucket that keeps versions keeps what was deleted, which breaks D1 of
//! [`Location::delete_bytes`] and with it the record of a removal. A lifecycle
//! rule or a replication that keeps deleted objects somewhere else is not
//! asked about and is a condition on whoever sets the bucket up.
//!
//! # How each guarantee is kept
//!
//! ```text
//! create_bytes   PutObject, If-None-Match: *
//!                  PreconditionFailed -> AlreadyExists      Conflict -> once more
//! bytes, size    GetObject, HeadObject;  Version = the entity tag
//! set_aside(v)   CopyObject  from the name, only if its tag is v,  to the aside key,
//!                              only if nothing is there
//!                  (PreconditionFailed: the aside key is there, or the name is not as read;
//!                   the delete below decides which)
//!                then DeleteObject, If-Match: v
//!                  done -> Moved   PreconditionFailed -> Changed   NotFound -> Gone
//!                copy NotFound: HeadObject -> Gone, or Changed
//! delete_bytes   DeleteObject                        NotFound is success (D2)
//! append         PutObject, If-None-Match: *          PreconditionFailed: the same item is there
//! entries        ListObjectsV2 under the document's folder, GetObject of each, form::decode
//! documents      ListObjectsV2 under bytes/ and entries/, Keys::parse
//! ```
//!
//! - The [`Version`] is the entity tag the place gave, kept as it was handed
//!   out (V2). For an object that is stored in plain or under a key of the
//!   place's own, the tag is the MD5 of the content, so the same content has
//!   the same version and different content has another (V1). Where a tag is
//!   not a digest of the content (an object encrypted with a key held in a
//!   key service, or in parts), it is a mark of that write: another write has
//!   another one, which V1 allows.
//! - A set-aside is two requests, and a stop between them leaves the bytes
//!   under the name and under the aside key. The next call with the same id
//!   and version finds the aside key taken (the copy answers
//!   `PreconditionFailed`) and goes on to the delete, so a stop at that point
//!   is finished by the next call, as G3 requires.
//! - The conditional delete is what makes S5 and S6 true: of calls that run
//!   together, one deletes and the others find nothing, so one is `Moved`, and
//!   no call returns while the name still holds the bytes of its version.
//! - Reads are of the object as it is now. S3 answers a read with the newest
//!   data after a write has returned, in any process (G0).
//!
//! # Limitations
//!
//! - A request puts or copies at most 5 GiB. Bytes over that are refused with
//!   an error of kind [`Denied`](docnook_core::app::LocationErrorKind::Denied)
//!   and nothing is written. A user of such sizes also raises the
//!   [`Timeouts`], whose defaults do not allow that much to go over a link.
//! - Calls are not retried by the client. A conditional write whose answer was
//!   lost and that was sent again would find its own bytes there and say
//!   `AlreadyExists` for bytes that this very call stored, which C3 forbids. A
//!   call that fails returns the error, and calling again is the caller's.
//! - `entries` reads the items of one document one after the other.
//!
//! # Errors
//!
//! A [`LocationError`] of kind `Unavailable` is a call that did not reach the
//! place or did not finish in time, a `429` or a `5xx` (call again), `Denied`
//! is `401` or `403` or bytes over the limit above (fix the credentials or the
//! size), and `Other` is anything else, including an answer this adapter does
//! not expect. [`ConnectError`] says which condition of the bucket failed.

use bytes::Bytes;
use docnook_core::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Stored, Version,
};
use docnook_core::domain::{ByteSize, Decoded, DocumentId, Entry};
use thiserror::Error;

use crate::form::{self, Reply};
use crate::settled::ROUNDS;
use crate::wire::{self, Marks, Settled, Store, Versioning};
use crate::{ConnectError, Place, Timeouts};

/// The place went on answering that another call conflicts with this one.
#[derive(Debug, Error)]
#[error("the place went on answering that another call conflicts with this one")]
struct StillConflicting;

/// A [`Location`] over a bucket of S3. See the module doc for what it
/// requires of the bucket and how it keeps each guarantee.
#[derive(Clone, Debug)]
pub struct AwsS3Location {
    store: Store,
}

impl AwsS3Location {
    /// Builds the location for `place` and checks the construction condition.
    ///
    /// # Errors
    ///
    /// [`ConnectError::VersionsKept`] when the bucket keeps earlier versions,
    /// and [`ConnectError::Place`] when the place could not be asked.
    pub async fn connect(place: Place, timeouts: Timeouts) -> Result<Self, ConnectError> {
        let client = wire::client(&place, timeouts).await;
        Self::connect_with(Store::new(client, &place, timeouts)).await
    }

    async fn connect_with(store: Store) -> Result<Self, ConnectError> {
        match store.versioning().await {
            Ok(Versioning::Off) => Ok(Self { store }),
            Ok(Versioning::Enabled | Versioning::Suspended) => Err(ConnectError::VersionsKept),
            Err(settled) => Err(ConnectError::Place(settled.into_error())),
        }
    }

    /// The location without the check, for tests that stand in for the place.
    #[cfg(test)]
    fn assume(store: Store) -> Self {
        Self { store }
    }

    /// The `PutObject` of one key that stores only where nothing is: `true`
    /// when this call stored it.
    async fn put_new(&self, key: &str, bytes: &Bytes) -> Result<bool, Settled> {
        let mut conflicts = 0;
        loop {
            match self.store.put(key, bytes.clone(), true).await {
                Ok(_) => return Ok(true),
                Err(settled) => match settled.reply() {
                    Reply::PreconditionFailed => return Ok(false),
                    Reply::Conflict if conflicts == 0 => conflicts += 1,
                    _ => return Err(settled),
                },
            }
        }
    }

    /// What the name holds, when a set-aside found nothing to take off.
    /// `Ok(None)` when it holds the bytes of `etag`, which a call that goes on
    /// has to deal with again.
    async fn what_is_there(
        &self,
        key: &str,
        etag: Option<&str>,
    ) -> Result<Option<SetAsideOutcome>, LocationError> {
        match self.store.head(key).await {
            Ok(head) if etag.is_some() && head.marks.etag.as_deref() == etag => Ok(None),
            Ok(_) => Ok(Some(SetAsideOutcome::Changed)),
            Err(settled) if settled.reply() == Reply::NotFound => Ok(Some(SetAsideOutcome::Gone)),
            Err(settled) => Err(settled.into_error()),
        }
    }
}

/// The tag a version was made from, when it can be one: text that a header may
/// hold. A version that cannot be a tag of this place's is one of no stored
/// object.
fn etag_of(version: &Version) -> Option<&str> {
    let text = std::str::from_utf8(version.as_bytes()).ok()?;
    (!text.is_empty() && text.bytes().all(|b| (0x20..0x7f).contains(&b))).then_some(text)
}

fn version_of(marks: &Marks) -> Result<Version, LocationError> {
    marks
        .etag
        .as_deref()
        .map(|etag| Version::new(Bytes::copy_from_slice(etag.as_bytes())))
        .ok_or_else(|| Settled::missing("entity tag").into_error())
}

impl Location for AwsS3Location {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        let key = self.store.keys().bytes(id);
        match self.put_new(&key, &bytes).await {
            Ok(true) => Ok(Created::Created),
            Ok(false) => Ok(Created::AlreadyExists),
            Err(settled) => Err(settled.into_error()),
        }
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Stored>, LocationError> {
        match self.store.get(&self.store.keys().bytes(id), None).await {
            Ok(read) => Ok(Some(Stored::new(read.bytes, version_of(&read.marks)?))),
            Err(settled) if settled.reply() == Reply::NotFound => Ok(None),
            Err(settled) => Err(settled.into_error()),
        }
    }

    async fn size(&self, id: &DocumentId) -> Result<Option<ByteSize>, LocationError> {
        match self.store.head(&self.store.keys().bytes(id)).await {
            Ok(head) => {
                let len = head
                    .len
                    .ok_or_else(|| Settled::missing("content length").into_error())?;
                Ok(Some(ByteSize::new(len)))
            }
            Err(settled) if settled.reply() == Reply::NotFound => Ok(None),
            Err(settled) => Err(settled.into_error()),
        }
    }

    async fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<SetAsideOutcome, LocationError> {
        let from = self.store.keys().bytes(id);
        let etag = etag_of(version);
        let Some(tag) = etag else {
            // No object of this place has such a tag, so nothing is taken off.
            return Ok(self
                .what_is_there(&from, None)
                .await?
                .unwrap_or(SetAsideOutcome::Changed));
        };
        let to = self.store.keys().aside(id, version);
        for _ in 0..ROUNDS {
            match self.store.copy_if_match(&from, &to, tag).await {
                Ok(()) => {}
                // The aside key is taken, or the name is not as it was read:
                // the delete below says which.
                Err(settled) if settled.reply() == Reply::PreconditionFailed => {}
                Err(settled) if settled.reply() == Reply::Conflict => continue,
                Err(settled) if settled.reply() == Reply::NotFound => {
                    if let Some(outcome) = self.what_is_there(&from, etag).await? {
                        return Ok(outcome);
                    }
                    continue;
                }
                Err(settled) => return Err(settled.into_error()),
            }
            match self.store.delete(&from, None, Some(tag)).await {
                Ok(()) => return Ok(SetAsideOutcome::Moved),
                Err(settled) => match settled.reply() {
                    Reply::PreconditionFailed => return Ok(SetAsideOutcome::Changed),
                    Reply::NotFound => return Ok(SetAsideOutcome::Gone),
                    Reply::Conflict => {}
                    _ => return Err(settled.into_error()),
                },
            }
        }
        Err(LocationError::new(
            LocationErrorKind::Unavailable,
            StillConflicting,
        ))
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        match self
            .store
            .delete(&self.store.keys().bytes(id), None, None)
            .await
        {
            Ok(()) => Ok(()),
            Err(settled) if settled.reply() == Reply::NotFound => Ok(()),
            Err(settled) => Err(settled.into_error()),
        }
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        let stored = form::encode(entry)
            .map_err(|error| LocationError::new(LocationErrorKind::Other, error))?;
        let key = self.store.keys().entry(entry.document(), &stored);
        // The same item that is there already is the entry stored once.
        self.put_new(&key, &Bytes::from(stored))
            .await
            .map(|_| ())
            .map_err(Settled::into_error)
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        self.store.entries(id).await
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        self.store.documents().await
    }
}

#[cfg(test)]
mod tests;
