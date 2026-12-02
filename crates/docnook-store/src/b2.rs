//! [`B2Location`]: a [`Location`] over a bucket of Backblaze B2, reached
//! through its S3-compatible API, which has no conditional write.
//!
//! The adapter keeps the guarantees of the port with what the API does
//! document: a bucket that keeps every version, a delete of one version by its
//! id, and a list of the versions of a key. What a conditional request would
//! decide at the place, a lock decides in this process, and that is why the
//! place has one writer. The keys and the form of what is stored are those of
//! [`crate::form`].
//!
//! # Construction condition
//!
//! Three conditions, the first checked and the other two stated:
//!
//! 1. **The bucket keeps versions.** [`B2Location::connect`] asks the place for
//!    the versioning state of the bucket and refuses
//!    [`ConnectError::VersionsNotKept`] unless it is enabled. The adapter
//!    replaces nothing, and relies on versions to lose nothing if a write ever
//!    replaced an object.
//! 2. **One process writes under the prefix.** `connect` takes a [`OneWriter`],
//!    which whoever builds the location writes to say that no other process
//!    writes under this prefix of this bucket. It cannot be checked. Two
//!    processes that write break C3 and S5 (see Limitations).
//! 3. **No lifecycle rule prunes versions.** A rule that deletes old versions
//!    of what is written here deletes what a stopped set-aside or delete relies
//!    on being kept. It cannot be checked.
//!
//! # Concurrent calls in the process
//!
//! One registry per process, [`Writers`], holds the locks. It is keyed by
//! (endpoint, bucket, prefix), so two values that point at the same prefix share
//! them. A prefix has a fixed number (256) of async mutexes, and the first
//! byte of the document id, which is a SHA-256 digest, picks one. A
//! `create_bytes`, `set_aside` or `delete_bytes` of an id takes its mutex for
//! the whole call, so those calls on one id run one at a time; ids that pick
//! the same mutex wait for each other, which costs time and nothing else. No
//! call holds two. Waiting for a mutex is bounded by the `lock_wait` given to
//! `connect` (S6 does not allow waiting forever): when it runs out the call
//! returns an error of kind
//! [`Unavailable`](docnook_core::app::LocationErrorKind::Unavailable) and has
//! written nothing. The endpoint is normalized before it is a key: it is read
//! as a URL, the scheme and the host are lowercase, a port that is the default
//! of the scheme and a trailing `/` are dropped, and the path is otherwise kept
//! as written, so `https://host` and `https://HOST/` are one place. An endpoint
//! that is not a URL is compared as text, with its trailing `/` dropped; two
//! texts that name one endpoint in another way (an address and a name for the
//! same host) are two registry keys.
//!
//! # How each guarantee is kept
//!
//! ```text
//! create_bytes   [lock of the id]
//!                  HeadObject  -> a live version: AlreadyExists
//!                  not found   -> PutObject -> Created
//! bytes, size    GetObject, HeadObject;  Version = the id of the version
//! set_aside(v)   [lock of the id]
//!                  HeadObject: not found -> Gone;  newest live version is not v -> Changed
//!                  GetObject of v
//!                  HeadObject of the aside key: not found -> PutObject there
//!                  DeleteObject of the version v -> Moved
//! delete_bytes   [lock of the id]
//!                  HeadObject (the newest live version), ListObjectVersions of the key
//!                  DeleteObject of each version: older ones, then the newest, then the
//!                  delete markers                    nothing found is success (D2)
//! append         PutObject (the same key holds the same content: no lock)
//! entries        ListObjectsV2 under the document's folder, GetObject of each, form::decode
//! documents      ListObjectsV2 under bytes/ and entries/, Keys::parse
//! ```
//!
//! - The [`Version`] is the id of the version the place gave. Another write of
//!   the same content is another version, which S1 allows (`Changed`). A
//!   delete of a version by its id removes that version and no other, so a
//!   set-aside takes off only the bytes it copied.
//! - If a call stops, C2 and the lists of G3 hold: after the put of a
//!   `create_bytes` there is one live version, the call's own; after the put of
//!   the aside key and before the delete of the name, the bytes are under both,
//!   and the next set-aside of the same id and version finds the aside key and
//!   goes on to the delete; in the middle of a `delete_bytes` the newest
//!   version is deleted last, so until then the bytes are as they were, and
//!   after it D1 holds (versions that the list missed can come back, see
//!   Limitations).
//! - The order in which the place lists versions is not documented and nothing
//!   here depends on it: `delete_bytes` takes the newest live version from a
//!   `HeadObject`, not from the list.
//!
//! # Limitations
//!
//! - **One writer.** Calls of two processes on the same id are not serialized:
//!   two `create_bytes` can both answer `Created` (C3) and two `set_aside` can
//!   both answer `Moved` (S5). That is why the construction condition says one
//!   process.
//! - **Consistency is not documented.** The API documents no read-after-write
//!   guarantee. Reads through this process come after the writes of this
//!   process, so they see them; a read in another process that starts after a
//!   write returned is not promised to see it (G0 between processes). Check
//!   it against the real place before relying on it (T-10, restoring from the
//!   place, is where it matters).
//! - The version list of a key may miss a version the place has not yet made
//!   visible; `delete_bytes` then leaves it, and D1 does not hold until it is
//!   listed and the call is made again. A removal that finds bytes where its
//!   record says there should be none reports it (`Library::remove` and
//!   `Library::verify` find an unfinished removal).
//! - A request puts or copies at most 5 GiB. Bytes over that are refused with an
//!   error of kind [`Denied`](docnook_core::app::LocationErrorKind::Denied) and
//!   nothing is written. A user of such sizes raises the [`Timeouts`], whose
//!   defaults do not allow that much to go over a link.
//! - Calls are not retried by the client (see the doc of
//!   [`AwsS3Location`](crate::s3::AwsS3Location) for why).
//!
//! # Errors
//!
//! As for [`AwsS3Location`](crate::s3::AwsS3Location), and: a call that waited
//! for the lock of its id longer than `lock_wait` returns `Unavailable` and
//! changed nothing, so it may be called again.
//! [`ConnectError::VersionsNotKept`] says the bucket does not keep versions.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use docnook_core::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Stored, Version,
};
use docnook_core::domain::{ByteSize, Decoded, DocumentId, Entry};
use thiserror::Error;
use tokio::sync::MutexGuard;

use crate::form::{self, Reply};
use crate::wire::{self, Marks, Settled, Store, Versioning};
use crate::{ConnectError, Place, Timeouts};

/// How many locks a prefix has.
const STRIPES: usize = 256;

/// A statement by whoever builds a [`B2Location`]: no process other than this
/// one writes under the prefix of the location in that bucket.
///
/// The adapter cannot check it, and it is what makes a lock in this process
/// enough to keep C3 and S5 (see the module doc). Writing it is the act of
/// saying so; a deploy that can run two copies of the service at once does not
/// meet it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OneWriter;

/// The locks of one prefix: a fixed number of async mutexes.
#[derive(Debug)]
struct Stripes {
    locks: Box<[tokio::sync::Mutex<()>]>,
}

impl Stripes {
    fn new() -> Self {
        Self {
            locks: (0..STRIPES).map(|_| tokio::sync::Mutex::new(())).collect(),
        }
    }

    /// The mutex that `id` picks: the first byte of the digest it is.
    fn of(&self, id: &DocumentId) -> &tokio::sync::Mutex<()> {
        &self.locks[usize::from(id.as_bytes()[0])]
    }
}

/// The key of a prefix in the registry: the endpoint as [`endpoint_key`] makes
/// it, the bucket and the prefix.
type PlaceKey = (String, String, String);

/// The endpoint in the form that is compared: read as a URL, whose scheme and
/// host are lowercase and whose default port is dropped, without a trailing
/// `/`. Text that is not a URL stays as written, without a trailing `/`.
fn endpoint_key(text: &str) -> String {
    let normal = reqwest::Url::parse(text).map_or_else(|_| text.to_owned(), String::from);
    normal.trim_end_matches('/').to_owned()
}

/// The locks of every prefix this process writes to, one set for each
/// (endpoint, bucket, prefix).
///
/// There is one registry for the process ([`Writers::global`]), which is what
/// [`B2Location::connect`] uses, so that two locations made for the same prefix
/// serialize their writes. The number of locks of a prefix is fixed and does
/// not grow with the ids written; the number of prefixes is what the process
/// connects to.
#[derive(Debug, Default)]
pub struct Writers {
    places: Mutex<HashMap<PlaceKey, Arc<Stripes>>>,
}

impl Writers {
    /// An empty registry. A process uses [`Writers::global`]; another registry
    /// is for a test that must not share locks with the rest.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The registry of this process.
    #[must_use]
    pub fn global() -> &'static Writers {
        static GLOBAL: OnceLock<Writers> = OnceLock::new();
        GLOBAL.get_or_init(Writers::new)
    }

    fn stripes(&self, place: &Place) -> Arc<Stripes> {
        let key = (
            endpoint_key(place.endpoint().unwrap_or_default()),
            place.bucket().to_owned(),
            place.prefix().as_str().to_owned(),
        );
        let mut places = self.places.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            places
                .entry(key)
                .or_insert_with(|| Arc::new(Stripes::new())),
        )
    }
}

/// The lock of an id was not free for as long as the call may wait.
#[derive(Debug, Error)]
#[error("the lock of the document was not free within {waited:?}")]
struct LockTimeout {
    waited: Duration,
}

/// A [`Location`] over a bucket of B2. See the module doc for what it
/// requires of the bucket and of whoever builds it, and how it keeps each
/// guarantee.
#[derive(Clone, Debug)]
pub struct B2Location {
    store: Store,
    stripes: Arc<Stripes>,
    lock_wait: Duration,
}

impl B2Location {
    /// Builds the location for `place`, takes the locks of its prefix from
    /// [`Writers::global`], and checks the construction condition that can be
    /// checked.
    ///
    /// `lock_wait` is how long a call may wait for the lock of its id; 120
    /// seconds is the value the default of [`Timeouts`] goes with. `one_writer`
    /// is the statement of the module doc.
    ///
    /// # Errors
    ///
    /// [`ConnectError::VersionsNotKept`] unless the bucket has versioning
    /// enabled, and [`ConnectError::Place`] when the place could not be asked.
    pub async fn connect(
        place: Place,
        timeouts: Timeouts,
        lock_wait: Duration,
        one_writer: OneWriter,
    ) -> Result<Self, ConnectError> {
        Self::connect_in(Writers::global(), place, timeouts, lock_wait, one_writer).await
    }

    /// As [`B2Location::connect`], with the locks taken from `writers`.
    ///
    /// # Errors
    ///
    /// As [`B2Location::connect`].
    pub async fn connect_in(
        writers: &Writers,
        place: Place,
        timeouts: Timeouts,
        lock_wait: Duration,
        _one_writer: OneWriter,
    ) -> Result<Self, ConnectError> {
        let client = wire::client(&place, timeouts).await;
        let store = Store::new(client, &place, timeouts);
        match store.versioning().await {
            Ok(Versioning::Enabled) => Ok(Self {
                stripes: writers.stripes(&place),
                store,
                lock_wait,
            }),
            Ok(Versioning::Off | Versioning::Suspended) => Err(ConnectError::VersionsNotKept),
            Err(settled) => Err(ConnectError::Place(settled.into_error())),
        }
    }

    /// The lock of `id`, waited for no longer than `lock_wait`.
    async fn lock(&self, id: &DocumentId) -> Result<MutexGuard<'_, ()>, LocationError> {
        tokio::time::timeout(self.lock_wait, self.stripes.of(id).lock())
            .await
            .map_err(|_| {
                LocationError::new(
                    LocationErrorKind::Unavailable,
                    LockTimeout {
                        waited: self.lock_wait,
                    },
                )
            })
    }
}

/// The version of what the place read: the id of the version.
fn version_of(marks: &Marks) -> Result<Version, LocationError> {
    marks
        .version_id
        .as_deref()
        .map(|id| Version::new(Bytes::copy_from_slice(id.as_bytes())))
        .ok_or_else(|| Settled::missing("version id").into_error())
}

fn newest(marks: &Marks) -> Result<&str, LocationError> {
    marks
        .version_id
        .as_deref()
        .ok_or_else(|| Settled::missing("version id").into_error())
}

impl Location for B2Location {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        let key = self.store.keys().bytes(id);
        let _held = self.lock(id).await?;
        match self.store.head(&key).await {
            Ok(_) => return Ok(Created::AlreadyExists),
            Err(settled) if settled.reply() == Reply::NotFound => {}
            Err(settled) => return Err(settled.into_error()),
        }
        self.store
            .put(&key, bytes, false)
            .await
            .map_err(Settled::into_error)?;
        Ok(Created::Created)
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
        let to = self.store.keys().aside(id, version);
        let _held = self.lock(id).await?;
        let head = match self.store.head(&from).await {
            Ok(head) => head,
            Err(settled) if settled.reply() == Reply::NotFound => {
                return Ok(SetAsideOutcome::Gone);
            }
            Err(settled) => return Err(settled.into_error()),
        };
        let current = newest(&head.marks)?;
        if current.as_bytes() != version.as_bytes() {
            return Ok(SetAsideOutcome::Changed);
        }
        let read = match self.store.get(&from, Some(current)).await {
            Ok(read) => read,
            Err(settled) if settled.reply() == Reply::NotFound => {
                return Ok(SetAsideOutcome::Gone);
            }
            Err(settled) => return Err(settled.into_error()),
        };
        match self.store.head(&to).await {
            // Kept already, by a call that stopped before it took the bytes off.
            Ok(_) => {}
            Err(settled) if settled.reply() == Reply::NotFound => {
                self.store
                    .put(&to, read.bytes, false)
                    .await
                    .map_err(Settled::into_error)?;
            }
            Err(settled) => return Err(settled.into_error()),
        }
        match self.store.delete(&from, Some(current), None).await {
            Ok(()) => Ok(SetAsideOutcome::Moved),
            Err(settled) => Err(settled.into_error()),
        }
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        let key = self.store.keys().bytes(id);
        let _held = self.lock(id).await?;
        let newest_live = match self.store.head(&key).await {
            Ok(head) => Some(newest(&head.marks)?.to_owned()),
            Err(settled) if settled.reply() == Reply::NotFound => None,
            Err(settled) => return Err(settled.into_error()),
        };
        let listed = self
            .store
            .versions(&key)
            .await
            .map_err(Settled::into_error)?;
        // Older versions first, so that a call that stops leaves the newest
        // bytes as they were; then the newest; then the delete markers, which
        // hide what is under them until they go.
        let older = listed
            .iter()
            .filter(|v| !v.marker && Some(v.version_id.as_str()) != newest_live.as_deref());
        let markers = listed.iter().filter(|v| v.marker);
        let order = older
            .map(|v| v.version_id.as_str())
            .chain(newest_live.as_deref())
            .chain(markers.map(|v| v.version_id.as_str()));
        for version_id in order {
            match self.store.delete(&key, Some(version_id), None).await {
                Ok(()) => {}
                Err(settled) if settled.reply() == Reply::NotFound => {}
                Err(settled) => return Err(settled.into_error()),
            }
        }
        Ok(())
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        let stored = form::encode(entry)
            .map_err(|error| LocationError::new(LocationErrorKind::Other, error))?;
        let key = self.store.keys().entry(entry.document(), &stored);
        self.store
            .put(&key, Bytes::from(stored), false)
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
