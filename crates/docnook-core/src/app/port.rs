//! The ports: what the use cases need from the outside world, declared here by
//! their consumer and implemented in [`crate::infra`].
//!
//! A method that waits is written `fn name(&self, ..) -> impl Future<Output =
//! ..> + Send`, not `async fn`. A future returned from an `async fn` in a trait
//! cannot be promised to be `Send`, and a server that runs a use case on
//! another thread needs that promise. The cost is that these traits cannot be
//! made into trait objects, so two kinds of location are put side by side by a
//! type that implements [`Location`] over both, not by a `dyn`.

use std::error::Error;
use std::fmt;
use std::future::Future;

use bytes::Bytes;
use thiserror::Error;

use crate::domain::{ByteSize, Decoded, DocumentId, Entry, Timestamp};

/// What [`Location::create_bytes`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Created {
    /// There were no bytes under the id, and these are now stored.
    Created,
    /// There were bytes under the id already, and they were left as they were.
    AlreadyExists,
}

/// A mark of the bytes a location held when they were read: the same mark
/// means the same stored object.
///
/// The location decides what is inside (a sequence number, an entity tag) and
/// nothing outside reads it: it is kept as it was handed out, compared for
/// equality, and given back to [`Location::set_aside`]. Two reads of bytes that
/// were not written again carry equal versions, and bytes that were deleted and
/// written again carry another.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(Bytes);

impl Version {
    /// Wraps the mark a location chose.
    #[must_use]
    pub fn new(token: impl Into<Bytes>) -> Self {
        Self(token.into())
    }

    /// The mark as the location wrote it, for the location to read back.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// What [`Location::bytes`] read: the bytes under an id, and the [`Version`]
/// they had when they were read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    bytes: Bytes,
    version: Version,
}

impl Stored {
    /// Gathers the bytes that were read and the version they had.
    #[must_use]
    pub fn new(bytes: Bytes, version: Version) -> Self {
        Self { bytes, version }
    }

    /// The bytes.
    #[must_use]
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }

    /// The version the bytes had when they were read.
    #[must_use]
    pub fn version(&self) -> &Version {
        &self.version
    }

    /// The bytes and their version.
    #[must_use]
    pub fn into_parts(self) -> (Bytes, Version) {
        (self.bytes, self.version)
    }
}

/// What [`Location::set_aside`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetAsideOutcome {
    /// The bytes under the id had the version that was given, and were moved
    /// out of the way of the name.
    Moved,
    /// The bytes under the id had another version: they were written again
    /// since they were read. Nothing was moved.
    Changed,
    /// There were no bytes under the id. Nothing was moved.
    Gone,
}

/// One place that keeps the bytes of documents and the entries about them
/// (rule 8 of the model), closed over one space: what a call reaches is decided
/// by whoever builds the location, never by an argument.
///
/// The methods are about one stored thing at a time and decide nothing about
/// documents: that a document's bytes are intact, what its record says and
/// what may be written are decided by the use cases and the domain. A location
/// stores and returns.
///
/// Every method can fail with a [`LocationError`] when the place cannot be
/// reached or refuses the call.
pub trait Location: Send + Sync {
    /// Stores `bytes` under `id` when nothing is stored under it, and says
    /// whether it did.
    ///
    /// Bytes under an id are never replaced (rule 11 of the model): an
    /// implementation must make "write only if absent" one operation of the
    /// place, not a check followed by a write, so that two writers racing
    /// cannot overwrite each other. It does not look at what the bytes are.
    fn create_bytes(
        &self,
        id: &DocumentId,
        bytes: Bytes,
    ) -> impl Future<Output = Result<Created, LocationError>> + Send;

    /// The bytes stored under `id` with the [`Version`] they have, or `None`
    /// when there are none. It returns what is stored, intact or not, and the
    /// version belongs to what was returned: one call, so that the bytes and
    /// their version cannot come from two different objects.
    fn bytes(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<Option<Stored>, LocationError>> + Send;

    /// How long the bytes stored under `id` are, or `None` when there are
    /// none, without reading them.
    fn size(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<Option<ByteSize>, LocationError>> + Send;

    /// Moves the bytes under `id` out of the way of the name, only when they
    /// still have `version`: the version they had when they were read.
    ///
    /// Comparing the version and moving are one operation of the place, not a
    /// check followed by a move, so that bytes written again after they were
    /// read are never the ones moved (rule 12 of the model). The bytes are not
    /// deleted, not changed and not written over anything: they are kept
    /// whole under a name the adapter makes from `id` and `version`, which
    /// holds only that one object, since one version names one object. After a
    /// [`SetAsideOutcome::Moved`], [`Location::bytes`] and [`Location::size`]
    /// answer `None` for `id`, and [`Location::documents`] does not list it
    /// for its bytes.
    fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> impl Future<Output = Result<SetAsideOutcome, LocationError>> + Send;

    /// Deletes the bytes stored under `id`. It succeeds when there are none.
    fn delete_bytes(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<(), LocationError>> + Send;

    /// Appends `entry`. Nothing already stored is changed.
    fn append(&self, entry: &Entry) -> impl Future<Output = Result<(), LocationError>> + Send;

    /// Every stored item found in the place of `id`, as the mapper contract in
    /// the [`domain`](crate::domain) module doc requires: one [`Decoded`] per
    /// stored item, none dropped, and none from another document's place.
    fn entries(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<Vec<Decoded>, LocationError>> + Send;

    /// Every document that has bytes or an entry in the location. The order is
    /// not defined, and a document may appear more than once.
    fn documents(&self) -> impl Future<Output = Result<Vec<DocumentId>, LocationError>> + Send;
}

/// The time on the writer's clock.
///
/// The domain never reads a clock, so the time comes in through this port. How
/// the writer's time becomes the time of an entry is decided by
/// [`Record::next_at`](crate::domain::Record::next_at).
pub trait Clock: Send + Sync {
    /// The time now, in milliseconds since the Unix epoch.
    fn now(&self) -> Timestamp;
}

/// Where the hash of a body is computed.
///
/// What a set of bytes hashes to is decided by [`DocumentId::digest`]. A body
/// can be large and hashing it takes a while, so running that computation is a
/// port: an implementation runs it where waiting is allowed, and the use cases
/// stay free of any runtime.
pub trait Digester: Send + Sync {
    /// The id of `bytes`, which is what [`DocumentId::digest`] returns for
    /// them. Cloning a [`Bytes`] is cheap.
    fn digest(&self, bytes: Bytes) -> impl Future<Output = Result<DocumentId, DigestError>> + Send;
}

/// The computation of a digest did not finish.
///
/// Hashing itself cannot fail. This is returned when the place that was to run
/// it stopped first, such as a runtime that shut down. Try again once it is
/// running.
#[derive(Debug, Error)]
#[error("the digest was not computed")]
pub struct DigestError {
    #[source]
    source: Box<dyn Error + Send + Sync>,
}

impl DigestError {
    /// Wraps the reason the computation did not finish.
    pub fn new(source: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self {
            source: source.into(),
        }
    }
}

/// How a [`LocationError`] failed, for a caller that wants to say so.
///
/// The use cases never branch on it: any failure of the location is a failure
/// of the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocationErrorKind {
    /// The place could not be reached or did not answer in time. The same call
    /// may succeed later.
    Unavailable,
    /// The place refused the call. Retrying it as it is will not help.
    Denied,
    /// Any other failure.
    Other,
}

impl fmt::Display for LocationErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "unavailable",
            Self::Denied => "denied",
            Self::Other => "failed",
        })
    }
}

/// A [`Location`] could not do what it was asked.
///
/// The outside world's own error is the [`source`](Error::source), so that
/// nothing past this layer has to know which place it came from, and
/// [`LocationError::kind`] says how it failed in the words of this layer.
#[derive(Debug, Error)]
#[error("the location {kind}")]
pub struct LocationError {
    kind: LocationErrorKind,
    #[source]
    source: Box<dyn Error + Send + Sync>,
}

impl LocationError {
    /// Wraps the failure of the place, saying how it failed.
    pub fn new(kind: LocationErrorKind, source: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self {
            kind,
            source: source.into(),
        }
    }

    /// How the call failed.
    #[must_use]
    pub fn kind(&self) -> LocationErrorKind {
        self.kind
    }
}
