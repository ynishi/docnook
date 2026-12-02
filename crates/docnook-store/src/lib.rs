//! Places that keep docnook's bytes and entries: the adapters of
//! [`Location`](docnook_core::app::Location) for object stores, and the stored
//! form they share.
//!
//! A [`Location`](docnook_core::app::Location) is one place that keeps the bytes of
//! documents and the entries about them (rule 8 of `docnook::model`). Its
//! contract (what a caller may rely on, as G0 to G3, C, B, S, D, A and V) is
//! stated in the doc of the trait, and an adapter keeps it or is not given the
//! trait. This crate holds the adapters for places that speak the S3 API and for
//! Google Cloud Storage, and keeps the heavy dependencies (the cloud SDK and the
//! HTTP stack) out of `docnook-core`.
//!
//! # Map
//!
//! ```text
//! docnook-core    app::Location (the contract; not changed by anything here)
//!                   ^
//! docnook-store   form   the stored form: keys, the JSON of an entry, the mapper contract,
//!                        what a place's answer means (Reply)       shared, knows no provider
//!                 wire   the client and the calls of the S3 API    shared, not an adapter
//!                 s3     AwsS3Location   Version = entity tag       conditional requests
//!                 b2     B2Location      Version = version id       versions kept, one writer,
//!                                                                    a lock for each id
//!                 gcs    GcsLocation     Version = generation       conditions on the generation
//!                                        (the JSON API over HTTP)   (no versions, no soft delete)
//! ```
//!
//! - [`form`]: where an item is kept, how an entry is written and read back,
//!   and the five things a place can answer. Read it first; it is where the
//!   mapper contract of `docnook_core::domain` is kept.
//! - [`s3`]: [`AwsS3Location`](s3::AwsS3Location), for Amazon S3 and for the
//!   places that keep S3's conditional requests.
//! - [`b2`]: [`B2Location`](b2::B2Location), for Backblaze B2, whose S3
//!   compatible API has no conditional write.
//! - [`gcs`]: [`GcsLocation`](gcs::GcsLocation), for Google Cloud Storage,
//!   which keeps the generation preconditions of its JSON API.
//!
//! The adapters do not use each other (`arch-lint.toml` says so), and nothing
//! outside `form` and the adapters' own modules reads a status.
//!
//! # Use
//!
//! A location is built for one space: a [`Place`] says the region, the bucket
//! and the [`Prefix`] the space lives under, and `connect` checks
//! the condition below before it gives the location. What decides the prefix
//! is whoever builds the location; nothing a caller passes can change it.
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use docnook_store::form::Prefix;
//! use docnook_store::s3::AwsS3Location;
//! use docnook_store::{Place, Timeouts};
//!
//! let place = Place::new("us-east-1", "my-bucket", Prefix::new("docs/")?);
//! let location = AwsS3Location::connect(place, Timeouts::default()).await?;
//! # let _ = location;
//! # Ok(()) }
//! ```
//!
//! A bucket of Google Cloud Storage is a [`GcsPlace`](gcs::GcsPlace) (the
//! credentials are the application default ones unless given):
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use docnook_store::form::Prefix;
//! use docnook_store::gcs::{GcsLocation, GcsPlace};
//! use docnook_store::Timeouts;
//!
//! let place = GcsPlace::new("my-bucket", Prefix::new("docs/")?);
//! let location = GcsLocation::connect(place, Timeouts::default()).await?;
//! # let _ = location;
//! # Ok(()) }
//! ```
//!
//! A bucket of B2 also takes the statement that one process writes under the
//! prefix, and a bound on waiting for a lock:
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use std::time::Duration;
//! use docnook_store::b2::{B2Location, OneWriter};
//! use docnook_store::form::Prefix;
//! use docnook_store::{Place, Timeouts};
//!
//! let place = Place::new("us-west-004", "my-bucket", Prefix::new("docs/")?)
//!     .with_endpoint("https://s3.us-west-004.backblazeb2.com");
//! let location = B2Location::connect(
//!     place,
//!     Timeouts::default(),
//!     Duration::from_secs(120),
//!     OneWriter,
//! )
//! .await?;
//! # let _ = location;
//! # Ok(()) }
//! ```
//!
//! # Construction conditions
//!
//! A place that cannot keep every guarantee is not given a `Location`
//! (the principle in `docnook_core::app`). Each adapter says what it needs of
//! the place, checks what can be checked when it is built, and states in its
//! own doc what cannot.
//!
//! | adapter | checked by `connect` | stated, not checked |
//! |---|---|---|
//! | [`AwsS3Location`](s3::AwsS3Location) | the bucket keeps no versions ([`ConnectError::VersionsKept`]) | no rule of the bucket keeps what is deleted somewhere it can be read |
//! | [`B2Location`](b2::B2Location) | the bucket keeps versions ([`ConnectError::VersionsNotKept`]) | one process writes under the prefix ([`OneWriter`](b2::OneWriter)); no lifecycle rule prunes versions |
//! | [`GcsLocation`](gcs::GcsLocation) | the bucket keeps no versions ([`ConnectError::VersionsKept`]) and no soft delete ([`ConnectError::SoftDeleteKept`]) | no rule of the bucket keeps what is deleted somewhere it can be read |
//!
//! A bucket that keeps earlier versions of a deleted object, or keeps it for a
//! while after it is deleted, breaks D1 of
//! [`Location::delete_bytes`](docnook_core::app::Location::delete_bytes) and with
//! it the record of a removal, which is why S3 and GCS refuse one. B2 is the other way:
//! it has no conditional write, so what S3 decides at the place the adapter
//! decides in the process, and versions are what lose nothing if it is wrong.
//!
//! # The calls
//!
//! - Every client gets timeouts when it is built ([`Timeouts`]); a call that
//!   waits longer ends with an error of kind
//!   [`Unavailable`](docnook_core::app::LocationErrorKind::Unavailable).
//! - The clients of S3 and B2 do not retry. A conditional write whose answer was
//!   lost and that was sent again would answer "already there" for bytes that the
//!   same call stored, and `create_bytes` would say `AlreadyExists` where C3 says
//!   `Created`. A call that fails returns the error and leaves a state G3 lists;
//!   calling again is the caller's.
//! - The GCS adapter bounds a request by the `attempt` and a whole call by the
//!   `operation`, since it makes several requests for one call. It makes a
//!   request again after a server error, `429` or `408`, as the retry strategy
//!   of the API allows for a read and for a write that carries a generation
//!   precondition (all of its writes do but the delete of `delete_bytes`, whose
//!   repeat finds nothing, D2), at most `ROUNDS` times in all and with a growing,
//!   random wait; a `create_bytes` that would have to guess between `Created` and
//!   `AlreadyExists` after that, and a `set_aside` that would have to guess
//!   between `Moved` and `Gone`, return `Unavailable` instead.
//!   See [`gcs`].
//! - For a place with an endpoint of its own ([`Place::with_endpoint`], as B2
//!   has), the checksum of a request is made only where the API requires it,
//!   since the places that are not AWS do not all take the newer default.
//!
//! # Security
//!
//! - Credentials come from the environment of the process (the environment
//!   variables, the shared config files, and the roles of an instance or a
//!   container, as the AWS SDK reads them; single sign-on and `credential_process`
//!   profiles are not built in) or from [`Place::with_credentials`]. For GCS they
//!   are the application default credentials of the `google-cloud-auth` crate, or
//!   the ones given to [`GcsPlace`](gcs::GcsPlace). They are held in memory
//!   for the client, are never written by this crate, and the debug text of a
//!   [`Place`] does not show the secret.
//! - What is stored is untrusted input, as everywhere: an item that is not an
//!   entry is an `Unreadable` that keeps its bytes, and nothing read from a
//!   place is executed or used as a path.
//! - The bytes are not encrypted by this crate; encryption at rest is the
//!   bucket's setting.
//!
//! # Compatibility
//!
//! The keys and the form of an entry (version 1 in [`form`]) are what is stored
//! for good. A later version of this crate reads what an earlier one wrote; an
//! item whose form it does not know is an `Unreadable` and is passed on.
//! The crate is not published.
//!
//! # Limitations
//!
//! - **B2: one writer, and what the API does not say.** Calls of two processes
//!   on one id are not ordered: two `create_bytes` can both answer `Created`
//!   (C3) and two `set_aside` both `Moved` (S5). B2's S3 compatible API
//!   documents no read-after-write guarantee, so a read in another process that
//!   starts after a write returned is not promised to see it (G0 between
//!   processes); a read in the writer's own process is, since the process
//!   reads after it wrote. The order in which B2 lists the versions of a key is
//!   not documented either, and nothing here depends on it. What the real place
//!   does has to be checked against it before anything restores from it. Details
//!   are in the doc of [`b2`].
//! - **5 GiB for S3 and B2.** One request puts or copies at most 5 GiB, and an
//!   upload is a single request, since the hash of a multipart upload is not the
//!   hash of the document. Bytes over the limit are refused with an error of
//!   kind `Denied` and nothing is written. A user of such sizes raises
//!   [`Timeouts`], whose defaults (30 seconds for a request, 120 for a call)
//!   are for much smaller bytes. GCS has no such limit here, and the same
//!   defaults hold for it.
//! - **GCS: a bucket made with the defaults is refused.** A new bucket keeps
//!   what is deleted for seven days (soft delete), and [`GcsLocation`](gcs::GcsLocation)
//!   refuses it until the retention is set to 0 (see [`gcs`]).
//! - **The tests run against stand-ins.** The contract tests run against
//!   in-process stand-ins of the S3 API and of the JSON API of GCS that copy what
//!   the places document, and the requests the S3 adapter sends are checked with
//!   the SDK's own mock. The GCS adapter's contract tests also run against an
//!   emulator of the JSON API when `DOCNOOK_TEST_GCS_ENDPOINT` names one (`just
//!   test-gcs`; they print a skip line otherwise). Where a real place differs
//!   from its documentation, only a test against that place can show it, and
//!   none is run here.
//! - `entries` reads the items of a document one after the other, and the
//!   lists are followed to their end.
//!
//! # Errors
//!
//! - [`ConnectError`], from `connect`: `VersionsKept`, `VersionsNotKept` and
//!   `SoftDeleteKept` say
//!   the bucket is not as the adapter needs (see the table above; the fix is
//!   the bucket's setting, never a retry), and `Place` says the place could
//!   not be asked, with the [`LocationError`]
//!   whose kind says why.
//! - [`LocationError`], from the methods of
//!   `Location`: `Unavailable` is a call that did not reach the place or did not
//!   finish in time, a `429` or a `5xx`, or a lock that was not free in time
//!   (call again); `Denied` is a `401` or `403`, or bytes over 5 GiB (fix the
//!   credentials or the size); `Other` is anything else. The place's own error
//!   is the `source`.
//! - [`form::PrefixError`] and [`form::EncodeError`]: see [`form`].
#![warn(missing_docs)]

use std::time::Duration;

use aws_sdk_s3::config::Credentials;
use docnook_core::app::LocationError;
use thiserror::Error;

pub mod b2;
pub mod form;
pub mod gcs;
pub mod s3;
mod settled;
mod wire;

#[cfg(test)]
mod fake_gcs;
#[cfg(test)]
mod fake_s3;

use form::Prefix;

/// How long a call may wait, and for what.
///
/// Every adapter sets both on its client when it is built, so that a call to a
/// place that does not answer ends: it returns an error of kind
/// [`Unavailable`](docnook_core::app::LocationErrorKind::Unavailable) and the
/// state it stopped in is one the contract lists (G3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeouts {
    attempt: Duration,
    operation: Duration,
}

impl Timeouts {
    /// A call waits `attempt` for the answer to a request, and `operation` for
    /// the whole of it, the body of an answer included.
    ///
    /// A request puts or copies at most 5 GiB, and that much does not go over
    /// a link in the default time: a user of such sizes raises both.
    #[must_use]
    pub fn new(attempt: Duration, operation: Duration) -> Self {
        Self { attempt, operation }
    }

    /// How long one request may take: 30 seconds unless set.
    #[must_use]
    pub fn attempt(&self) -> Duration {
        self.attempt
    }

    /// How long a whole call may take: 120 seconds unless set.
    #[must_use]
    pub fn operation(&self) -> Duration {
        self.operation
    }
}

impl Default for Timeouts {
    fn default() -> Self {
        Self::new(Duration::from_secs(30), Duration::from_secs(120))
    }
}

/// Where one space is kept in a place that speaks the S3 API: the region, the
/// bucket and the [`Prefix`], and when it is not the provider's own endpoint
/// or the credentials of the environment, those.
///
/// Credentials are never read from anything but the environment of the
/// process or this value, and are never written anywhere by this crate.
#[derive(Clone, Debug)]
pub struct Place {
    region: String,
    bucket: String,
    prefix: Prefix,
    endpoint: Option<String>,
    credentials: Option<Credentials>,
}

impl Place {
    /// The space under `prefix` in `bucket`, reached with the credentials the
    /// environment of the process gives.
    #[must_use]
    pub fn new(region: impl Into<String>, bucket: impl Into<String>, prefix: Prefix) -> Self {
        Self {
            region: region.into(),
            bucket: bucket.into(),
            prefix,
            endpoint: None,
            credentials: None,
        }
    }

    /// Reaches the place at `url`, the endpoint of a provider that is not AWS
    /// (or of a stand-in), with the bucket in the path of the request.
    #[must_use]
    pub fn with_endpoint(mut self, url: impl Into<String>) -> Self {
        self.endpoint = Some(url.into());
        self
    }

    /// Reaches the place with these credentials instead of the environment's.
    #[must_use]
    pub fn with_credentials(
        mut self,
        access_key_id: impl Into<String>,
        secret_access_key: impl Into<String>,
    ) -> Self {
        self.credentials = Some(Credentials::new(
            access_key_id,
            secret_access_key,
            None,
            None,
            "docnook-store",
        ));
        self
    }

    pub(crate) fn region(&self) -> &str {
        &self.region
    }

    pub(crate) fn bucket(&self) -> &str {
        &self.bucket
    }

    pub(crate) fn prefix(&self) -> &Prefix {
        &self.prefix
    }

    pub(crate) fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    pub(crate) fn credentials(&self) -> Option<&Credentials> {
        self.credentials.as_ref()
    }
}

/// A place was not given as a location: its construction condition does not
/// hold, or it could not be asked.
///
/// Each adapter states its condition in its own doc; the variant says which one
/// failed. None of them is repaired by the adapter, since what would repair it
/// (switching versions off, or on) changes the place for everything else that
/// uses it.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ConnectError {
    /// The place keeps earlier versions of what is deleted, so that a deleted
    /// object can still be read, which breaks D1 of
    /// [`Location::delete_bytes`](docnook_core::app::Location::delete_bytes).
    /// Switch versioning off for the bucket (a bucket that has had it on can
    /// only be suspended, which also keeps what was kept: use another bucket).
    #[error("the place keeps earlier versions of what is deleted")]
    VersionsKept,
    /// The place does not keep earlier versions, which the adapter relies on
    /// to lose nothing when a write replaces an object. Switch versioning on
    /// for the bucket.
    #[error("the place does not keep earlier versions of what is overwritten or deleted")]
    VersionsNotKept,
    /// The place keeps what is deleted for a while (soft delete), so that a
    /// deleted object can still be restored and read, which breaks D1 as well.
    /// Set the retention of the bucket to 0.
    #[error("the place keeps what is deleted for a while")]
    SoftDeleteKept,
    /// The place could not be asked how it is set up.
    #[error("the place could not be asked how it is set up")]
    Place(#[source] LocationError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeouts_are_set_unless_given() {
        let default = Timeouts::default();
        assert_eq!(default.attempt(), Duration::from_secs(30));
        assert_eq!(default.operation(), Duration::from_secs(120));
        let given = Timeouts::new(Duration::from_secs(1), Duration::from_secs(2));
        assert_eq!(
            (given.attempt(), given.operation()),
            (Duration::from_secs(1), Duration::from_secs(2))
        );
    }

    #[test]
    fn the_secret_of_a_place_is_not_in_its_debug_text() {
        let place = Place::new("r", "b", Prefix::new("p/").expect("a prefix"))
            .with_credentials("the-key-id", "the-secret-value");
        let text = format!("{place:?}");
        assert!(!text.contains("the-secret-value"), "{text}");
    }
}
