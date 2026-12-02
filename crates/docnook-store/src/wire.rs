//! What the adapters over the S3 API have in common: the client, the calls of
//! the API they use, and reading what came back.
//!
//! This is not an adapter and it decides nothing about a [`Location`]: which
//! call an operation of the port is made of, and what an answer means for the
//! operation, belong to each adapter. What belongs here is what is the same
//! whatever the place: how a client is built (timeouts always set, no retries,
//! the checksum rule for a custom endpoint), which status or failure becomes
//! which [`Answer`], and the two reads that are not tied to a guarantee of the
//! port (the entries of a document and the documents of a place).
//!
//! # Flow
//!
//! ```text
//! adapter --Store::put / get / head / delete / copy / list / versions--> the SDK
//!                                                       |
//!            Ok(output) <-------------------------------+
//!            Err(Settled { Reply, source })  <--- answer_of(SdkError) --form::reply--> Reply
//!
//! the adapter branches on Settled::reply() (a form::Reply) and never on a status
//! ```
//!
//! # Why the calls are not retried
//!
//! The client is built with retries off. A conditional write whose answer was
//! lost and that was sent again would find its own bytes there and answer
//! "already there", and [`Location::create_bytes`] would say `AlreadyExists`
//! for bytes that this very call stored (C3). A call that fails is returned as
//! `Err` and stops midway at a state the contract lists (G3); the caller
//! decides to call again.

use std::error::Error;

use aws_sdk_s3::Client;
use aws_sdk_s3::config::http::HttpResponse;
use aws_sdk_s3::config::retry::RetryConfig;
use aws_sdk_s3::config::timeout::TimeoutConfig;
use aws_sdk_s3::config::{BehaviorVersion, Region, RequestChecksumCalculation};
use aws_sdk_s3::error::SdkError;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::BucketVersioningStatus;
use bytes::Bytes;
use docnook_core::app::{LocationError, LocationErrorKind};
use docnook_core::domain::{Decoded, DocumentId};
use thiserror::Error;

use crate::form::{self, Answer, Keys, Reply};
use crate::{Place, Timeouts};

/// The most one request can put or copy, in bytes: 5 GiB.
pub(crate) const MAX_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// A request that was not sent because its bytes do not fit in one.
#[derive(Debug, Error)]
#[error("{len} bytes do not fit in one request, the limit is {MAX_BYTES}")]
struct TooLarge {
    len: u64,
}

/// A body that could not be read to its end.
#[derive(Debug, Error)]
#[error("the body of the answer could not be read")]
struct BodyFailed(#[source] Box<dyn Error + Send + Sync>);

/// A body that was not read to its end in time.
#[derive(Debug, Error)]
#[error("the body of the answer was not read in time")]
struct BodyTimeout;

pub(crate) use crate::settled::Settled;

fn answer_of<E>(error: &SdkError<E, HttpResponse>) -> Answer {
    match error {
        SdkError::TimeoutError(_) => Answer::Timeout,
        SdkError::DispatchFailure(failure) if failure.is_timeout() => Answer::Timeout,
        SdkError::DispatchFailure(_) => Answer::Transport,
        SdkError::ResponseError(_) | SdkError::ServiceError(_) => error
            .raw_response()
            .map_or(Answer::Other, |raw| Answer::Status(raw.status().as_u16())),
        _ => Answer::Other,
    }
}

/// Reads what an SDK call came to. A call that was done is its output.
pub(crate) fn settle<T, E>(result: Result<T, SdkError<E, HttpResponse>>) -> Result<T, Settled>
where
    E: Error + Send + Sync + 'static,
{
    result.map_err(|error| Settled::answered(answer_of(&error), error))
}

/// The mark of what a read or a write came to, as the place gave it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Marks {
    pub(crate) etag: Option<String>,
    pub(crate) version_id: Option<String>,
}

/// What a `GetObject` read.
#[derive(Debug)]
pub(crate) struct Fetched {
    pub(crate) bytes: Bytes,
    pub(crate) marks: Marks,
}

/// What a `HeadObject` read.
#[derive(Debug)]
pub(crate) struct Headed {
    /// The length of the object, when the answer says it.
    pub(crate) len: Option<u64>,
    pub(crate) marks: Marks,
}

/// One version of a key, or a delete marker.
#[derive(Debug)]
pub(crate) struct Listed {
    pub(crate) version_id: String,
    pub(crate) marker: bool,
}

/// What the place says about keeping versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Versioning {
    /// Versions were never switched on.
    Off,
    /// Switched on: every write and delete keeps what it replaces.
    Enabled,
    /// Switched on once and suspended since, or a state this SDK does not
    /// name: what was kept is still kept.
    Suspended,
}

/// A bucket under a prefix, reached through one client.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    client: Client,
    bucket: String,
    keys: Keys,
    timeouts: Timeouts,
}

/// Builds the client of the S3 API for `place`.
///
/// Timeouts are always set. The checksum of a request is made only when the
/// API requires it for a place that has an endpoint of its own, since not
/// every compatible place takes the checksum of the newer default.
pub(crate) async fn client(place: &Place, timeouts: Timeouts) -> Client {
    let mut loader = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::new(place.region().to_owned()))
        .timeout_config(
            TimeoutConfig::builder()
                .operation_attempt_timeout(timeouts.attempt())
                .operation_timeout(timeouts.operation())
                .build(),
        )
        .retry_config(RetryConfig::disabled());
    if let Some(credentials) = place.credentials() {
        loader = loader.credentials_provider(credentials.clone());
    }
    if let Some(endpoint) = place.endpoint() {
        loader = loader.endpoint_url(endpoint);
    }
    let shared = loader.load().await;
    let mut config = aws_sdk_s3::config::Builder::from(&shared);
    if place.endpoint().is_some() {
        config = config
            .force_path_style(true)
            .request_checksum_calculation(RequestChecksumCalculation::WhenRequired);
    }
    Client::from_conf(config.build())
}

impl Store {
    pub(crate) fn new(client: Client, place: &Place, timeouts: Timeouts) -> Self {
        Self {
            client,
            bucket: place.bucket().to_owned(),
            keys: Keys::new(place.prefix().clone()),
            timeouts,
        }
    }

    pub(crate) fn keys(&self) -> &Keys {
        &self.keys
    }

    /// The client, for a test that looks at how it was set up.
    #[cfg(test)]
    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    /// `PutObject`. With `create_only` the request says `If-None-Match: *`, so
    /// that the place stores the object only when nothing is under the key.
    pub(crate) async fn put(
        &self,
        key: &str,
        body: Bytes,
        create_only: bool,
    ) -> Result<Marks, Settled> {
        let len = u64::try_from(body.len()).unwrap_or(u64::MAX);
        if len > MAX_BYTES {
            return Err(Settled::failed(LocationErrorKind::Denied, TooLarge { len }));
        }
        let mut request = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(key)
            .body(ByteStream::from(body));
        if create_only {
            request = request.if_none_match("*");
        }
        let output = settle(request.send().await)?;
        Ok(Marks {
            etag: output.e_tag().map(str::to_owned),
            version_id: output.version_id().map(str::to_owned),
        })
    }

    /// `GetObject`, of the newest version or of `version_id`.
    pub(crate) async fn get(
        &self,
        key: &str,
        version_id: Option<&str>,
    ) -> Result<Fetched, Settled> {
        let started = tokio::time::Instant::now();
        let mut request = self.client.get_object().bucket(&self.bucket).key(key);
        if let Some(version_id) = version_id {
            request = request.version_id(version_id);
        }
        let output = settle(request.send().await)?;
        let marks = Marks {
            etag: output.e_tag().map(str::to_owned),
            version_id: output.version_id().map(str::to_owned),
        };
        // The operation bounds the whole call, the body included: the body gets
        // what is left of it once the answer has come.
        let left = self.timeouts.operation().saturating_sub(started.elapsed());
        let collected = tokio::time::timeout(left, output.body.collect())
            .await
            .map_err(|_| Settled::failed(LocationErrorKind::Unavailable, BodyTimeout))?
            .map_err(|error| {
                Settled::failed(LocationErrorKind::Unavailable, BodyFailed(error.into()))
            })?;
        Ok(Fetched {
            bytes: collected.into_bytes(),
            marks,
        })
    }

    /// `HeadObject` of the newest version.
    pub(crate) async fn head(&self, key: &str) -> Result<Headed, Settled> {
        let output = settle(
            self.client
                .head_object()
                .bucket(&self.bucket)
                .key(key)
                .send()
                .await,
        )?;
        Ok(Headed {
            len: output
                .content_length()
                .and_then(|len| u64::try_from(len).ok()),
            marks: Marks {
                etag: output.e_tag().map(str::to_owned),
                version_id: output.version_id().map(str::to_owned),
            },
        })
    }

    /// `DeleteObject` of the key, or of one version, and with `if_match` only
    /// when the entity tag is that.
    pub(crate) async fn delete(
        &self,
        key: &str,
        version_id: Option<&str>,
        if_match: Option<&str>,
    ) -> Result<(), Settled> {
        let mut request = self.client.delete_object().bucket(&self.bucket).key(key);
        if let Some(version_id) = version_id {
            request = request.version_id(version_id);
        }
        if let Some(etag) = if_match {
            request = request.if_match(etag);
        }
        settle(request.send().await).map(|_| ())
    }

    /// `CopyObject` of `from` to `to`, which is done only when `from` still has
    /// the entity tag `etag` and nothing is under `to`.
    pub(crate) async fn copy_if_match(
        &self,
        from: &str,
        to: &str,
        etag: &str,
    ) -> Result<(), Settled> {
        settle(
            self.client
                .copy_object()
                .bucket(&self.bucket)
                .key(to)
                .copy_source(format!("{}/{from}", self.bucket))
                .copy_source_if_match(etag)
                .if_none_match("*")
                .send()
                .await,
        )
        .map(|_| ())
    }

    /// `ListObjectsV2`: every key under `prefix`, the pages followed to the
    /// end. The order is the place's.
    pub(crate) async fn list(&self, prefix: &str) -> Result<Vec<String>, Settled> {
        let mut keys = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut request = self
                .client
                .list_objects_v2()
                .bucket(&self.bucket)
                .prefix(prefix);
            if let Some(token) = token.take() {
                request = request.continuation_token(token);
            }
            let page = settle(request.send().await)?;
            keys.extend(
                page.contents()
                    .iter()
                    .filter_map(|o| o.key().map(str::to_owned)),
            );
            match (page.is_truncated(), page.next_continuation_token()) {
                (Some(true), Some(next)) => token = Some(next.to_owned()),
                (Some(true), None) => return Err(Settled::missing("continuation token")),
                _ => return Ok(keys),
            }
        }
    }

    /// `ListObjectVersions`: every version and delete marker of `key`, the
    /// pages followed to the end. The order is the place's, and nothing
    /// depends on it.
    pub(crate) async fn versions(&self, key: &str) -> Result<Vec<Listed>, Settled> {
        let mut found = Vec::new();
        let mut marker: Option<(String, Option<String>)> = None;
        loop {
            let mut request = self
                .client
                .list_object_versions()
                .bucket(&self.bucket)
                .prefix(key);
            if let Some((key_marker, version_marker)) = marker.take() {
                request = request.key_marker(key_marker);
                if let Some(version_marker) = version_marker {
                    request = request.version_id_marker(version_marker);
                }
            }
            let page = settle(request.send().await)?;
            for version in page.versions() {
                if let (Some(k), Some(v)) = (version.key(), version.version_id())
                    && k == key
                {
                    found.push(Listed {
                        version_id: v.to_owned(),
                        marker: false,
                    });
                }
            }
            for deleted in page.delete_markers() {
                if let (Some(k), Some(v)) = (deleted.key(), deleted.version_id())
                    && k == key
                {
                    found.push(Listed {
                        version_id: v.to_owned(),
                        marker: true,
                    });
                }
            }
            match (page.is_truncated(), page.next_key_marker()) {
                (Some(true), Some(next)) => {
                    marker = Some((
                        next.to_owned(),
                        page.next_version_id_marker().map(str::to_owned),
                    ));
                }
                (Some(true), None) => return Err(Settled::missing("key marker")),
                _ => return Ok(found),
            }
        }
    }

    /// `GetBucketVersioning`.
    pub(crate) async fn versioning(&self) -> Result<Versioning, Settled> {
        let output = settle(
            self.client
                .get_bucket_versioning()
                .bucket(&self.bucket)
                .send()
                .await,
        )?;
        Ok(match output.status() {
            None => Versioning::Off,
            Some(BucketVersioningStatus::Enabled) => Versioning::Enabled,
            // A state this version of the SDK does not know is not "off".
            Some(_) => Versioning::Suspended,
        })
    }

    /// Every item stored in the place of `id`, each as the one
    /// [`Decoded`] of its bytes (the mapper contract in [`form`]).
    ///
    /// An item that was listed and is gone when it is read is not stored any
    /// more and is not counted.
    pub(crate) async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        let keys = self
            .list(&self.keys.entries_of(id))
            .await
            .map_err(Settled::into_error)?;
        let mut items = Vec::with_capacity(keys.len());
        for key in keys {
            match self.get(&key, None).await {
                Ok(read) => items.push(form::decode(&read.bytes)),
                Err(settled) if settled.reply() == Reply::NotFound => {}
                Err(settled) => return Err(settled.into_error()),
            }
        }
        Ok(items)
    }

    /// Every document that has bytes or an entry in the place.
    pub(crate) async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        let mut found = self
            .list(&self.keys.bytes_dir())
            .await
            .map_err(Settled::into_error)?;
        found.extend(
            self.list(&self.keys.entries_dir())
                .await
                .map_err(Settled::into_error)?,
        );
        Ok(self.keys.documents(found.iter().map(String::as_str)))
    }
}
