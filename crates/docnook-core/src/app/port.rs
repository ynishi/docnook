//! The ports: what the use cases need from the outside world, declared here by
//! their consumer and implemented in [`crate::infra`].
//!
//! A method that waits is written `fn name(&self, ..) -> impl Future<Output =
//! ..> + Send`, not `async fn`. A future returned from an `async fn` in a trait
//! cannot be promised to be `Send`, and a server that runs a use case on
//! another thread needs that promise. The cost is that these traits cannot be
//! made into trait objects, so two kinds of location are put side by side by a
//! type that implements [`Location`] over both, not by a `dyn`.
//!
//! # What a port promises
//!
//! A port states what its caller can observe, and nothing about how an adapter
//! brings it about. Whether a method is one request of the place or several,
//! whether the place is asked conditionally, and whether the adapter relies on
//! a version kept by the place or on a lock, are the adapter's own choice and
//! are written nowhere in a contract. The contract of [`Location`] is its doc
//! and the docs of its methods, with the guarantees named so that a test and a
//! use case can point at one.
//!
//! A place that cannot keep every guarantee is not given a [`Location`]: a use
//! case would then rely on something that is not true of it. Whether an
//! adapter keeps them is decided by the contract tests in the workspace crate
//! `docnook-location-tests`, which an adapter's own tests call.

use std::error::Error;
use std::fmt;
use std::future::Future;

use bytes::Bytes;
use thiserror::Error;

use crate::domain::{ByteSize, Decoded, DocumentId, Entry, Timestamp};

/// What [`Location::create_bytes`] did.
///
/// This is the one place that says whether the bytes were written by the call
/// or were there already (C3 of [`Location::create_bytes`]); a caller does not
/// work it out another way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Created {
    /// There were no bytes under the id before the call, and these are now
    /// stored.
    Created,
    /// There were bytes under the id before the call, and they were left as
    /// they were.
    AlreadyExists,
}

/// A mark of the bytes a location held when they were read.
///
/// - **V1.** The same version means the same content, and different content
///   has different versions. The other direction is not promised: the same
///   content can carry different versions, for instance when it was written
///   again or written in parts. A location may use a mark stronger than this,
///   one that changes with every write.
/// - **V2.** The location decides what is inside (a sequence number, an
///   entity tag) and nothing outside reads it: it is kept as it was handed
///   out, compared for equality, and given back to [`Location::set_aside`].
/// - **V3.** While the bytes under an id are not written again, every read of
///   them carries the same version. The same content gets another version only
///   through another write.
///
/// A place whose mark is a checksum of the content keeps V1 only as long as
/// no two different contents have the same checksum. Making two contents that
/// share the checksum and also the SHA-256 name they are stored under is not
/// defended against.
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
///
/// The two belong to one stored object (B1 of [`Location::bytes`]): the
/// version is never that of another object than the bytes.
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
///
/// This is the one place that says whether the call took bytes off the id, and
/// what stood there when it did not (S3 and S4 of [`Location::set_aside`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetAsideOutcome {
    /// This call took the bytes off the id and kept them under another name.
    Moved,
    /// This call took nothing off, and the id holds bytes of another version
    /// than the one given. Their content may be the same.
    Changed,
    /// This call took nothing off, and the id holds nothing. Whether another
    /// call took the bytes off first is not said.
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
///
/// # The contract
///
/// What follows is everything a caller may rely on, and it is stated as what
/// the caller can observe. Each method adds its own guarantees under their
/// names, with what it leaves behind when it stops midway and what it does not
/// promise while other calls run.
///
/// - **G0, a result is seen.** When a call returns `Ok`, every read that
///   starts afterwards sees its result, through any `Location` that points at
///   the same place, one in another process included.
/// - **G1, other calls at the same time.** The guarantees of the methods hold
///   while other calls on the same id, from other processes too, are running.
///   Where a method says they do not, nothing is promised.
/// - **G2, no mechanism.** How a guarantee is kept is not part of the
///   contract. The adapter chooses it, and the contract is its observable
///   result only.
/// - **G3, a stop midway.** A call that stops before it returns, because the
///   process dies or because it returns `Err`, leaves one of the states its
///   method lists under "If it stops midway", and no other; a method that
///   lists none (a read) changes nothing. A caller that gets `Err` does not
///   know which.
///
/// A place that keeps earlier versions of an object, so that a deleted object
/// can still be read, breaks D1 of [`Location::delete_bytes`] and with it the
/// record of a removal. An adapter for such a place checks when it is built, as
/// far as it can, that what is deleted is not kept, and where it cannot check
/// it states the condition in its own doc.
pub trait Location: Send + Sync {
    /// Stores `bytes` under `id` when nothing is stored under it, and says
    /// whether it did. Bytes under an id are never replaced (rule 11 of the
    /// model).
    ///
    /// - **C1.** When it returns `Ok`, [`Location::bytes`] answers `Some` for
    ///   `id`. Not promised while a [`Location::set_aside`] or a
    ///   [`Location::delete_bytes`] of the same id runs at the same time;
    ///   [`Library::add`](crate::app::Library::add) then answers
    ///   [`AddError::ReadBackMismatch`](crate::app::AddError::ReadBackMismatch).
    /// - **C2.** When there were bytes under `id` before the call, what
    ///   [`Location::bytes`] answers for `id` is those bytes while the call
    ///   runs and after it returns. The earlier bytes are not lost, and there
    ///   is no moment at which other content can be read.
    /// - **C3.** It returns [`Created::Created`] only when there were no bytes
    ///   under `id` before the call, and [`Created::AlreadyExists`] otherwise.
    ///   Of calls on the same `id` that run at the same time, at most one
    ///   returns [`Created::Created`].
    /// - **C4.** It does not look at what the bytes are.
    ///
    /// If it stops midway, under `id` there is nothing, or the bytes that were
    /// passed, or the bytes that were there before. C2 holds then too.
    fn create_bytes(
        &self,
        id: &DocumentId,
        bytes: Bytes,
    ) -> impl Future<Output = Result<Created, LocationError>> + Send;

    /// The bytes stored under `id` with the [`Version`] they have, or `None`
    /// when there are none. It returns what is stored, intact or not.
    ///
    /// - **B1.** The bytes and the version are those of one stored object, the
    ///   one `id` pointed at at that moment. They never come from two objects.
    /// - **B2.** Two calls that return the same version returned the same
    ///   bytes.
    ///
    /// What the versions mean is in [`Version`] (V1 to V3).
    fn bytes(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<Option<Stored>, LocationError>> + Send;

    /// How long the bytes stored under `id` are, or `None` when there are
    /// none, without reading them.
    ///
    /// It is the length of what [`Location::bytes`] returns for `id` at the
    /// same moment.
    fn size(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<Option<ByteSize>, LocationError>> + Send;

    /// Takes the bytes under `id` off the name and keeps them whole under
    /// another, if they are the bytes that were read as `version` (rule 12 of
    /// the model).
    ///
    /// - **S1.** It takes off only bytes with the content that `version` was
    ///   read from. Bytes of another content are never taken off, bytes
    ///   written after `version` was read among them. Bytes of the same
    ///   content but another version (the same content written again) may be
    ///   taken off or left, as the adapter can; taken off, the result is
    ///   [`SetAsideOutcome::Moved`], left, it is [`SetAsideOutcome::Changed`].
    ///   Rule 12 holds either way, since the content is what was read.
    /// - **S2.** What is taken off is not deleted, not changed and not written
    ///   over anything: it is kept whole under a name the adapter makes from
    ///   `id` and `version`. When something is under that name already, it is
    ///   the same content, and it is neither written over nor put there again.
    /// - **S3.** [`SetAsideOutcome::Moved`] means this call took the bytes off
    ///   `id`. When it returns, [`Location::bytes`] and [`Location::size`] do
    ///   not answer those bytes for `id`, and [`Location::documents`] does not
    ///   list `id` for them.
    /// - **S4.** When this call took nothing off, the result says what `id`
    ///   holds as the call returns. [`SetAsideOutcome::Changed`]: `id` holds
    ///   bytes of a version other than `version`, whatever their content.
    ///   [`SetAsideOutcome::Gone`]: `id` holds nothing. Whether another call
    ///   took the bytes of `version` off first is not asked.
    /// - **S5.** Of calls with the same `id` and `version` that run at the same
    ///   time, at most one returns [`SetAsideOutcome::Moved`].
    /// - **S6.** Whatever the result, when the call returns `Ok`, `id` does not
    ///   hold the bytes of `version`. When it does hold them as the call
    ///   starts, this call takes them off, or waits until a call running at the
    ///   same time has finished taking them off; it does not return with them
    ///   left on `id`. If the call it waits for stops, it does not wait
    ///   forever: it takes them off itself, or returns `Err`.
    ///
    /// If it stops midway, the content of `version` can be read under `id`,
    /// or is kept under the other name, or both; it is never in neither. When
    /// it is in both, the next call with the same `id` and `version` finishes
    /// taking it off.
    fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> impl Future<Output = Result<SetAsideOutcome, LocationError>> + Send;

    /// Deletes the bytes stored under `id`.
    ///
    /// - **D1.** When it returns `Ok`, [`Location::bytes`] and
    ///   [`Location::size`] answer `None` for `id`, and [`Location::documents`]
    ///   does not list `id` for its bytes. Bytes that [`Location::set_aside`]
    ///   put elsewhere are not touched.
    /// - **D2.** It succeeds when there are no bytes.
    ///
    /// If it stops midway, the bytes are as they were, or as D1 says. In a
    /// place that keeps earlier versions the newest bytes can be gone while an
    /// earlier version is read for `id`; [`Library::remove`](crate::app::Library::remove)
    /// then finds an unfinished removal and deletes again.
    ///
    /// What is not promised: a [`Location::create_bytes`] of the same id that
    /// runs at the same time. D1 may not hold when it returns.
    fn delete_bytes(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<(), LocationError>> + Send;

    /// Appends `entry`.
    ///
    /// - **A1.** When it returns `Ok`, `entry` is read as one of the items of
    ///   [`Location::entries`] for the document of the entry.
    /// - **A2.** It does not change or remove any item already stored, and
    ///   entries appended at the same time all stay. When the same entry is
    ///   appended twice, whether one item or two are stored is not promised;
    ///   [`Record::fold`](crate::domain::Record::fold) counts such a repeat
    ///   once.
    ///
    /// If it stops midway, the entry is not stored, or it is. A half-written
    /// item can be left; it is read as an [`Unreadable`](crate::domain::Unreadable)
    /// by the mapper contract in the [`domain`](crate::domain) module doc, and
    /// the record of that document stays partial.
    fn append(&self, entry: &Entry) -> impl Future<Output = Result<(), LocationError>> + Send;

    /// Every stored item found in the place of `id`, as the mapper contract in
    /// the [`domain`](crate::domain) module doc requires: one [`Decoded`] per
    /// stored item, none dropped, and none from another document's place. The
    /// order is not defined, and an entry may come more than once.
    fn entries(
        &self,
        id: &DocumentId,
    ) -> impl Future<Output = Result<Vec<Decoded>, LocationError>> + Send;

    /// Every document that has bytes or an entry in the location. The order is
    /// not defined, and a document may appear more than once. Bytes that
    /// [`Location::set_aside`] took off a name do not make that document
    /// appear.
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
