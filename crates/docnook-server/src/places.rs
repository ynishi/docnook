//! The places the spaces are kept in, and what the server puts around them: what
//! [`connect`] builds, and the memory a read is held to.
//!
//! The ports of `docnook-core` cannot be trait objects (a method that waits returns
//! `impl Future`, see [`docnook_core::app`]), so the place that a configuration
//! names is chosen by an enum that implements [`Location`] over each of them:
//! [`AnyLocation`]. A new place is one more variant and nothing else here changes.
//! [`Budgeted`] wraps any location and counts the bytes it reads against the
//! [`Budget`]. A [`SpaceLibrary`] is the use cases over one space's location, with
//! the name of the space.
//!
//! ```text
//! config::StoreConfig + Space ──connect──> AnyLocation { Memory | S3 | Gcs | B2 }
//!                                              │  wrapped by
//!                                          Budgeted<AnyLocation>      counts what bytes() returns
//!                                              │  under
//!                                  Library<Budgeted<AnyLocation>, SystemClock, BlockingDigester>
//!                                              │  closed in
//!                                          SpaceLibrary { library, space }  ──> tokens::Grant
//! ```
//!
//! The prefix of a space in the bucket is the root the operator configured, then the
//! name of the space, then `/`, so two spaces never share a prefix and nothing a
//! caller sends can change it ([`Prefix`] is built here, from a [`Space`] that only
//! the token table names).
//!
//! # What `Budgeted` holds a read to
//!
//! [`Budgeted::bytes`] asks the length first ([`Location::size`]), takes that much
//! from the [`Budget`] (from the reservation of an add when there is one, see
//! [`crate::budget`]), and only then reads. The permit becomes the owner of the
//! bytes it counts, through [`Bytes::from_owner`], so it is given back when the last
//! clone of those bytes is dropped: when the use case is done with them, or, for a
//! get, when its body has been handed to the connection or the time to send it is
//! over (see [`crate::send`]). Bytes that came out longer than the
//! length asked (an object that was replaced between the two calls) are counted for
//! the rest before they are returned.
//!
//! When the budget refuses, the use case sees what it sees of any place that does
//! not answer: a [`LocationError`], whose kind is the one place that decides what a
//! refusal is called here:
//!
//! | [`BudgetRefused`] | kind of the [`LocationError`] | what the client sees |
//! |---|---|---|
//! | `Busy` | [`Unavailable`](LocationErrorKind::Unavailable) | 503 `unavailable`, try again |
//! | `TooLarge` | [`Other`](LocationErrorKind::Other) | 500 `internal`: a limit of the server, not of the request |
//!
//! `entries` and `documents` are not counted; they are lists of small items.
//!
//! # Errors
//!
//! - [`SpaceError`]: a name that is not `[a-z0-9-]{1,63}`. Fix it in the token table.
//! - [`ConnectError`]: the place of a space could not be used. `Prefix` is a root and
//!   a space that make a prefix that is too long (shorten the root); `Store` is the
//!   condition of the adapter that failed, which says to change the bucket, never to
//!   retry (see `docnook_store`).

use std::sync::Arc;

use bytes::Bytes;
use docnook_core::app::{
    Created, Library, Location, LocationError, LocationErrorKind, SetAsideOutcome, Stored, Version,
};
use docnook_core::domain::{ByteSize, Decoded, DocumentId, Entry};
use docnook_core::infra::{BlockingDigester, MemoryLocation, SystemClock};
use docnook_store::Place;
use docnook_store::b2::B2Location;
use docnook_store::form::{Prefix, PrefixError};
use docnook_store::gcs::{GcsLocation, GcsPlace};
use docnook_store::s3::AwsS3Location;
use thiserror::Error;

use crate::budget::{Budget, BudgetRefused, Permit};
use crate::config::StoreConfig;

/// The name of a space: 1 to 63 characters of `a-z`, `0-9` and `-`.
///
/// Which space a call reaches is decided by the token and by nothing else, so this
/// is a value that only the token table makes; it is also the folder of the space
/// in the bucket, which is why the alphabet is that narrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Space(String);

/// A name that is not a [`Space`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SpaceError {
    /// The name is empty.
    #[error("the name of a space is empty")]
    Empty,
    /// The name is longer than 63 bytes.
    #[error("the name of a space is {found} bytes long, the limit is 63")]
    TooLong {
        /// The length found, in bytes.
        found: usize,
    },
    /// A character is not `a-z`, `0-9` or `-`.
    #[error("the name of a space has a character that is not allowed at byte {at}")]
    Forbidden {
        /// Byte position of the first such character.
        at: usize,
    },
}

impl Space {
    const MAX: usize = 63;

    /// Checks `text` against the rules of a space name.
    ///
    /// # Errors
    ///
    /// [`SpaceError`] when the text is empty, over 63 bytes, or holds a character
    /// outside `a-z 0-9 -`.
    pub fn new(text: &str) -> Result<Self, SpaceError> {
        if text.is_empty() {
            return Err(SpaceError::Empty);
        }
        if text.len() > Self::MAX {
            return Err(SpaceError::TooLong { found: text.len() });
        }
        if let Some((at, _)) = text
            .char_indices()
            .find(|&(_, c)| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        {
            return Err(SpaceError::Forbidden { at });
        }
        Ok(Self(text.to_owned()))
    }

    /// The name as given.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A [`Location`] that is one of the places the server can be configured with.
#[derive(Debug)]
pub enum AnyLocation {
    /// Kept in memory, for tests and for trying the server out.
    Memory(MemoryLocation),
    /// A bucket that speaks the S3 API.
    S3(AwsS3Location),
    /// A bucket of Google Cloud Storage.
    Gcs(GcsLocation),
    /// A bucket of Backblaze B2.
    B2(B2Location),
}

impl Location for AnyLocation {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        match self {
            Self::Memory(place) => place.create_bytes(id, bytes).await,
            Self::S3(place) => place.create_bytes(id, bytes).await,
            Self::Gcs(place) => place.create_bytes(id, bytes).await,
            Self::B2(place) => place.create_bytes(id, bytes).await,
        }
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Stored>, LocationError> {
        match self {
            Self::Memory(place) => place.bytes(id).await,
            Self::S3(place) => place.bytes(id).await,
            Self::Gcs(place) => place.bytes(id).await,
            Self::B2(place) => place.bytes(id).await,
        }
    }

    async fn size(&self, id: &DocumentId) -> Result<Option<ByteSize>, LocationError> {
        match self {
            Self::Memory(place) => place.size(id).await,
            Self::S3(place) => place.size(id).await,
            Self::Gcs(place) => place.size(id).await,
            Self::B2(place) => place.size(id).await,
        }
    }

    async fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<SetAsideOutcome, LocationError> {
        match self {
            Self::Memory(place) => place.set_aside(id, version).await,
            Self::S3(place) => place.set_aside(id, version).await,
            Self::Gcs(place) => place.set_aside(id, version).await,
            Self::B2(place) => place.set_aside(id, version).await,
        }
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        match self {
            Self::Memory(place) => place.delete_bytes(id).await,
            Self::S3(place) => place.delete_bytes(id).await,
            Self::Gcs(place) => place.delete_bytes(id).await,
            Self::B2(place) => place.delete_bytes(id).await,
        }
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        match self {
            Self::Memory(place) => place.append(entry).await,
            Self::S3(place) => place.append(entry).await,
            Self::Gcs(place) => place.append(entry).await,
            Self::B2(place) => place.append(entry).await,
        }
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        match self {
            Self::Memory(place) => place.entries(id).await,
            Self::S3(place) => place.entries(id).await,
            Self::Gcs(place) => place.entries(id).await,
            Self::B2(place) => place.entries(id).await,
        }
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        match self {
            Self::Memory(place) => place.documents().await,
            Self::S3(place) => place.documents().await,
            Self::Gcs(place) => place.documents().await,
            Self::B2(place) => place.documents().await,
        }
    }
}

/// A [`Location`] whose reads are counted against a [`Budget`]; every other method
/// is the location's own. See the module doc.
#[derive(Debug)]
pub struct Budgeted<L> {
    inner: L,
    budget: Arc<Budget>,
}

impl<L> Budgeted<L> {
    /// Wraps `inner`, counting what its `bytes` returns against `budget`.
    #[must_use]
    pub fn new(inner: L, budget: Arc<Budget>) -> Self {
        Self { inner, budget }
    }
}

/// How a refusal of the budget is told to a use case: the one place that maps a
/// [`BudgetRefused`] to the kind of a [`LocationError`].
fn refused(refusal: BudgetRefused) -> LocationError {
    let kind = match refusal {
        BudgetRefused::Busy => LocationErrorKind::Unavailable,
        BudgetRefused::TooLarge => LocationErrorKind::Other,
    };
    LocationError::new(kind, refusal)
}

/// Bytes and the permits that count them; the owner `Bytes::from_owner` keeps alive
/// for as long as any clone of the bytes lives.
struct Held {
    data: Bytes,
    _permits: Vec<Permit>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

impl<L: Location> Location for Budgeted<L> {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        self.inner.create_bytes(id, bytes).await
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Stored>, LocationError> {
        let Some(size) = self.inner.size(id).await? else {
            return Ok(None);
        };
        let mut permits = vec![self.budget.take(size.get()).await.map_err(refused)?];
        let Some(stored) = self.inner.bytes(id).await? else {
            return Ok(None);
        };
        let (data, version) = stored.into_parts();
        let counted = permits.iter().map(Permit::counted).sum::<u64>();
        let length = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if length > counted {
            // Longer than the length that was asked: count the rest before the bytes
            // are handed on, so that what is held is never more than what is counted.
            permits.push(self.budget.take(length - counted).await.map_err(refused)?);
        }
        let owned = Bytes::from_owner(Held {
            data,
            _permits: permits,
        });
        Ok(Some(Stored::new(owned, version)))
    }

    async fn size(&self, id: &DocumentId) -> Result<Option<ByteSize>, LocationError> {
        self.inner.size(id).await
    }

    async fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<SetAsideOutcome, LocationError> {
        self.inner.set_aside(id, version).await
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        self.inner.delete_bytes(id).await
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        self.inner.append(entry).await
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        self.inner.entries(id).await
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        self.inner.documents().await
    }
}

/// The use cases over one space, and the space's name.
///
/// It is held by [`Grant`](crate::tokens::Grant) and by nothing else: no accessor
/// outside this crate gives the [`Library`] out, so the only way to call a use case
/// is through a grant of a token that names this space.
#[derive(Debug)]
pub struct SpaceLibrary {
    library: Library<Budgeted<AnyLocation>, SystemClock, BlockingDigester>,
    space: Space,
}

impl SpaceLibrary {
    /// The use cases over `location`, for `space`, with its reads counted against
    /// `budget`.
    #[must_use]
    pub fn over(space: Space, location: AnyLocation, budget: Arc<Budget>) -> Self {
        Self {
            library: Library::new(
                Budgeted::new(location, budget),
                SystemClock,
                BlockingDigester,
            ),
            space,
        }
    }

    /// The name of the space.
    #[must_use]
    pub fn space(&self) -> &Space {
        &self.space
    }

    pub(crate) fn library(&self) -> &Library<Budgeted<AnyLocation>, SystemClock, BlockingDigester> {
        &self.library
    }
}

/// The place of a space could not be used.
#[derive(Debug, Error)]
pub enum ConnectError {
    /// The root of the configuration and the name of the space do not make a prefix.
    #[error("the root and the space `{space}` do not make a prefix")]
    Prefix {
        /// The space.
        space: String,
        /// Which rule of a prefix failed.
        #[source]
        why: PrefixError,
    },
    /// The place was not given as a location: its construction condition does not
    /// hold, or it could not be asked.
    #[error("the place of the space `{space}` cannot be used")]
    Store {
        /// The space.
        space: String,
        /// What the adapter said.
        #[source]
        why: docnook_store::ConnectError,
    },
}

/// Builds the use cases over the place `store` names, for `space`.
///
/// The space is kept under `<root>/<space>/` in the bucket, and the adapter checks
/// the construction condition it states (see `docnook_store`) before it answers. A
/// memory store is a fresh one for each space.
///
/// # Errors
///
/// See [`ConnectError`]. A failure here is a failure to start: the server does not
/// run with a space it cannot reach.
pub async fn connect(
    store: &StoreConfig,
    space: &Space,
    budget: &Arc<Budget>,
) -> Result<SpaceLibrary, ConnectError> {
    let name = space.as_str();
    let location = match store {
        StoreConfig::Memory => AnyLocation::Memory(MemoryLocation::new()),
        StoreConfig::S3 { remote, region } => {
            let place = Place::new(
                region.clone(),
                remote.bucket(),
                prefix(remote.root(), name)?,
            );
            let place = match remote.endpoint() {
                Some(endpoint) => place.with_endpoint(endpoint),
                None => place,
            };
            AnyLocation::S3(
                AwsS3Location::connect(place, remote.timeouts())
                    .await
                    .map_err(|why| store_error(name, why))?,
            )
        }
        StoreConfig::Gcs { remote } => {
            let place = GcsPlace::new(remote.bucket(), prefix(remote.root(), name)?);
            let place = match remote.endpoint() {
                Some(endpoint) => place.with_endpoint(endpoint),
                None => place,
            };
            AnyLocation::Gcs(
                GcsLocation::connect(place, remote.timeouts())
                    .await
                    .map_err(|why| store_error(name, why))?,
            )
        }
        StoreConfig::B2 {
            remote,
            region,
            key_id,
            application_key,
            lock_wait,
            writers,
        } => {
            let place = Place::new(
                region.clone(),
                remote.bucket(),
                prefix(remote.root(), name)?,
            )
            .with_credentials(key_id.expose(), application_key.expose());
            let place = match remote.endpoint() {
                Some(endpoint) => place.with_endpoint(endpoint),
                None => place,
            };
            AnyLocation::B2(
                B2Location::connect(place, remote.timeouts(), *lock_wait, *writers)
                    .await
                    .map_err(|why| store_error(name, why))?,
            )
        }
    };
    Ok(SpaceLibrary::over(
        space.clone(),
        location,
        Arc::clone(budget),
    ))
}

fn prefix(root: &str, space: &str) -> Result<Prefix, ConnectError> {
    Prefix::new(&format!("{root}{space}/")).map_err(|why| ConnectError::Prefix {
        space: space.to_owned(),
        why,
    })
}

fn store_error(space: &str, why: docnook_store::ConnectError) -> ConnectError {
    ConnectError::Store {
        space: space.to_owned(),
        why,
    }
}
