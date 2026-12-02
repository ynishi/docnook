//! [`GcsLocation`]: a [`Location`] over a bucket of Google Cloud Storage,
//! reached through its JSON API.
//!
//! The adapter leaves every guarantee of the port to the generation
//! preconditions of the API, as [`AwsS3Location`](crate::s3::AwsS3Location)
//! leaves them to S3's conditional requests: none of them needs a lock, so any
//! number of processes can write to the same prefix (G1). The keys and the form
//! of what is stored are those of [`crate::form`].
//!
//! The requests are made over HTTP with `reqwest` and not with the official
//! storage crate: that crate has delete, list, rewrite and the read of a bucket
//! only on its gRPC client, and a place that is to be tested with an emulator
//! of the JSON API cannot be reached that way. Credentials come from the
//! official `google-cloud-auth` crate: the application default credentials, or
//! the ones given with [`GcsPlace::with_credentials`], or none with
//! [`GcsPlace::anonymous`] (for an emulator).
//!
//! # Construction conditions
//!
//! [`GcsLocation::connect`] reads the bucket and refuses it when
//!
//! - it keeps earlier versions (`versioning.enabled`): [`ConnectError::VersionsKept`];
//! - it keeps what is deleted for a while (`softDeletePolicy.retentionDurationSeconds`
//!   is more than 0): [`ConnectError::SoftDeleteKept`].
//!
//! Either makes a deleted object readable again, which breaks D1 of
//! [`Location::delete_bytes`] and with it the record of a removal. A new bucket
//! has a soft delete retention of seven days; set it to 0 for the bucket this
//! adapter uses. A rule of the bucket that copies what is deleted somewhere
//! else is not asked about and is a condition on whoever sets the bucket up.
//! A bucket that does not say what its soft delete policy is (an emulator that
//! has none) is taken as having none.
//!
//! # How each guarantee is kept
//!
//! ```text
//! create_bytes   upload, ifGenerationMatch=0      PreconditionFailed -> AlreadyExists
//!                                                 Conflict -> once more
//! bytes          metadata (the generation), then the media of that generation;
//!                Version = the generation          NotFound after metadata: read again
//! size           metadata
//! set_aside(v)   rewrite  from the name, sourceGeneration=v, ifSourceGenerationMatch=v,
//!                         to the aside name with ifGenerationMatch=0 (called again with the
//!                         rewrite token until it says it is done)
//!                  (PreconditionFailed: the aside key is there, or the name is not as read;
//!                   the delete below decides which)
//!                then delete of the name, generation=v, ifGenerationMatch=v
//!                  done -> Moved
//!                  NotFound or PreconditionFailed -> metadata:
//!                    nothing -> Gone, another generation -> Changed
//!                rewrite NotFound: the same question of the metadata
//! delete_bytes   delete                            NotFound is success (D2)
//! append         upload, ifGenerationMatch=0       PreconditionFailed: the same item is there
//! entries        list under the document's folder, media of each, form::decode
//! documents      list under bytes/ and entries/, Keys::parse
//! ```
//!
//! - The [`Version`] is the generation, which the place makes new with every
//!   write of the name: a different write has another version, and the same
//!   content written again has another (S1 allows `Changed`). A read gives the
//!   bytes of one generation, since the media is asked for the generation the
//!   metadata gave (B1).
//! - A set-aside is a rewrite and a delete, and a stop between them leaves the
//!   bytes under the name and under the aside key. The next call with the same
//!   id and version finds the aside key taken (the rewrite answers
//!   `PreconditionFailed`) and goes on to the delete (G3).
//! - A delete that names a generation the name does not hold is answered
//!   `NotFound` or `PreconditionFailed`, and which of the two is not something
//!   the documentation fixes, and neither says what the name holds. The adapter
//!   does not rely on either: both are asked of the metadata, which says whether
//!   the name holds nothing (`Gone`) or another generation (`Changed`), as S4
//!   needs.
//! - Reads are of the object as it is now, and the place is strongly consistent
//!   for them (G0).
//!
//! # Limitations
//!
//! - A read is two requests (the metadata and the media), and a name that is
//!   deleted and written between them is read again, up to three times, and
//!   then reported as `Unavailable`.
//! - A request that is answered with a server error (`5xx`), `429` or `408` is
//!   made again, as the retry strategy of the API
//!   (<https://cloud.google.com/storage/docs/retry-strategy>) allows for a request
//!   that is safe to repeat: every read, and every write that carries a
//!   generation precondition, which is every write this adapter makes but the
//!   delete of `delete_bytes`. That delete names no generation; made again after
//!   it was applied, it finds nothing, which is D2, and a `create_bytes` of the
//!   same id that runs at the same time is not promised by D1. It is
//!   made at most `ROUNDS` (3) times in all, with a wait that doubles from 100 ms
//!   and is random between a half of it and all of it, and the wait is cut short by
//!   the `operation` of the [`Timeouts`]; the last error is the one returned. A
//!   timeout or a failure to reach the place is not made again. This is the
//!   difference from [`AwsS3Location`](crate::s3::AwsS3Location), whose client
//!   does not retry. A write that is made again after a server error may have been
//!   applied by the first request, and the precondition then fails because of it:
//!   a rewrite of `set_aside` that finds its aside key taken goes on to the
//!   delete, as for a call that stopped midway; a delete of `set_aside` that finds
//!   the generation gone could not say `Moved` (S5) or `Gone` (S3, S4) truly, and
//!   returns an error of kind `Unavailable` with the name clear and the bytes kept
//!   under the aside key; an `append` takes it as the entry that is stored; and a
//!   `create_bytes`, which could not say `Created` or `AlreadyExists` truly, returns
//!   an error of kind `Unavailable` and leaves the bytes stored, also when the
//!   doubt came before a conflict that it tried once more.
//! - A request waits at most the `attempt` of the [`Timeouts`], and a whole call
//!   at most the `operation`; a call that is cut short leaves a state G3 lists.
//! - `entries` reads the items of one document one after the other.
//! - The tests run against a stand-in of the JSON API that copies its
//!   documentation, and, when `DOCNOOK_TEST_GCS_ENDPOINT` names one, against
//!   an emulator of it. Where a real bucket differs, only a test against it can
//!   show.
//!
//! # Errors
//!
//! As for [`AwsS3Location`](crate::s3::AwsS3Location): `Unavailable` is a
//! call that did not reach the place or did not finish in time, a `429` or a
//! `5xx`, or the refusal of credentials that could not be fetched this time;
//! `Denied` is `401` or `403`; `Other` is anything else. [`ConnectError`] says
//! which condition of the bucket failed.

use std::future::Future;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::Duration;

use bytes::Bytes;
use docnook_core::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Stored, Version,
};
use docnook_core::domain::{ByteSize, Decoded, DocumentId, Entry};
use google_cloud_auth::credentials::{self, CacheableResource, Credentials};
use http::{Extensions, HeaderMap};
use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use thiserror::Error;

use crate::form::{self, Answer, Keys, Prefix, Reply};
use crate::settled::{ROUNDS, Settled};
use crate::{ConnectError, Timeouts};

/// How many calls of a rewrite one set-aside makes at most.
const REWRITE_STEPS: usize = 1000;

const DEFAULT_ENDPOINT: &str = "https://storage.googleapis.com";

/// What the credentials are asked to be good for.
const SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_write";

/// Where one space is kept in a bucket of Google Cloud Storage: the bucket
/// and the [`Prefix`], and when it is not the provider's own endpoint or the
/// application default credentials, those.
#[derive(Clone, Debug)]
pub struct GcsPlace {
    bucket: String,
    prefix: Prefix,
    endpoint: Option<String>,
    credentials: Option<Credentials>,
}

impl GcsPlace {
    /// The space under `prefix` in `bucket`, reached with the application
    /// default credentials.
    #[must_use]
    pub fn new(bucket: impl Into<String>, prefix: Prefix) -> Self {
        Self {
            bucket: bucket.into(),
            prefix,
            endpoint: None,
            credentials: None,
        }
    }

    /// Reaches the place at `url` (for example, an emulator), where the path of
    /// a request is the one of the JSON API.
    #[must_use]
    pub fn with_endpoint(mut self, url: impl Into<String>) -> Self {
        self.endpoint = Some(url.into());
        self
    }

    /// Reaches the place with these credentials instead of the application
    /// default ones.
    #[must_use]
    pub fn with_credentials(mut self, credentials: Credentials) -> Self {
        self.credentials = Some(credentials);
        self
    }

    /// Reaches the place without credentials, which only an emulator takes.
    #[must_use]
    pub fn anonymous(self) -> Self {
        self.with_credentials(credentials::anonymous::Builder::new().build())
    }
}

/// The place answered with a status that was not a success.
#[derive(Debug, Error)]
#[error("the place answered with the status {0}")]
struct HttpStatus(u16);

/// The answer could not be read as what the API says it is.
#[derive(Debug, Error)]
#[error("the answer is not what the API says: {0}")]
struct BadAnswer(String);

/// The whole of a call took longer than it may.
#[derive(Debug, Error)]
#[error("the call did not finish within {0:?}")]
struct CallTimeout(Duration);

/// The name went on changing while it was read, or the place went on answering
/// that another call conflicts.
#[derive(Debug, Error)]
#[error("the name went on changing, or conflicting, under the call")]
struct StillChanging;

/// A request that was made again after it may have been applied found the
/// place's precondition failed, or the generation gone, which it cannot tell
/// from its own effect.
#[derive(Debug, Error)]
#[error(
    "a request made again after it may have been applied found its own effect, or another call's"
)]
struct AnswerLost;

/// What `put_new` came to.
enum Put {
    /// The request that stored the bytes was answered.
    Stored,
    /// The name was taken, and no request of the call had been made twice.
    Existed,
    /// The name was taken, and a request had been made again after a server
    /// error: the call may have stored it itself.
    Doubtful,
}

/// How long the wait before the first request that is made again may be at most;
/// the wait doubles with each, and is a random time between half of it and all.
const BACKOFF: Duration = Duration::from_millis(100);

/// Waits before request number `attempt + 1` (counting from 0 the first that was
/// made again): exponential, with jitter so that calls that failed together do
/// not come back together. The wait is cut short by the time of the operation.
async fn backoff(attempt: usize) {
    let ceiling = BACKOFF.saturating_mul(1u32 << attempt.min(16));
    let spread = RandomState::new().build_hasher().finish();
    let half = ceiling / 2;
    let jitter = half.mul_f64((spread % 1000) as f64 / 1000.0);
    tokio::time::sleep(half + jitter).await;
}

/// A number that the API writes as text and an emulator may write as a number.
#[derive(Deserialize)]
#[serde(untagged)]
enum Num {
    Text(String),
    Int(u64),
}

impl Num {
    fn text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Int(number) => number.to_string(),
        }
    }

    fn int(&self) -> Option<u64> {
        match self {
            Self::Text(text) => text.parse().ok(),
            Self::Int(number) => Some(*number),
        }
    }
}

#[derive(Deserialize)]
struct ObjectMeta {
    generation: Num,
    size: Option<Num>,
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    items: Vec<ListedObject>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct ListedObject {
    name: String,
}

#[derive(Deserialize)]
struct RewriteStep {
    #[serde(default)]
    done: bool,
    #[serde(rename = "rewriteToken")]
    rewrite_token: Option<String>,
}

#[derive(Deserialize)]
struct BucketInfo {
    versioning: Option<Versioning>,
    #[serde(rename = "softDeletePolicy")]
    soft_delete_policy: Option<SoftDelete>,
}

#[derive(Deserialize)]
struct Versioning {
    enabled: Option<bool>,
}

#[derive(Deserialize)]
struct SoftDelete {
    #[serde(rename = "retentionDurationSeconds")]
    retention: Option<Num>,
}

/// Percent-encodes `text` for a path segment or a query value: everything but
/// the unreserved characters.
fn enc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn answer_of(error: &reqwest::Error) -> Answer {
    if error.is_timeout() {
        Answer::Timeout
    } else if error.is_connect() || error.is_request() || error.is_body() {
        Answer::Transport
    } else {
        Answer::Other
    }
}

fn transport(error: reqwest::Error) -> Settled {
    Settled::answered(answer_of(&error), error)
}

fn parse<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, Settled> {
    serde_json::from_slice(bytes)
        .map_err(|error| Settled::failed(LocationErrorKind::Other, BadAnswer(error.to_string())))
}

/// The generation a version was made from, when it can be one: digits.
fn generation_of(version: &Version) -> Option<&str> {
    let text = std::str::from_utf8(version.as_bytes()).ok()?;
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

/// A [`Location`] over a bucket of Google Cloud Storage. See the module doc for
/// what it requires of the bucket and how it keeps each guarantee.
#[derive(Clone, Debug)]
pub struct GcsLocation {
    http: reqwest::Client,
    base: String,
    bucket: String,
    keys: Keys,
    credentials: Credentials,
    timeouts: Timeouts,
}

impl GcsLocation {
    /// Builds the location for `place` and checks the construction conditions.
    ///
    /// # Errors
    ///
    /// [`ConnectError::VersionsKept`] when the bucket keeps earlier versions,
    /// [`ConnectError::SoftDeleteKept`] when it keeps what is deleted for a
    /// while, and [`ConnectError::Place`] when the credentials could not be
    /// made or the bucket could not be read.
    pub async fn connect(place: GcsPlace, timeouts: Timeouts) -> Result<Self, ConnectError> {
        let credentials = match place.credentials {
            Some(credentials) => credentials,
            None => credentials::Builder::default()
                .with_scopes([SCOPE])
                .build()
                .map_err(|error| {
                    ConnectError::Place(LocationError::new(LocationErrorKind::Denied, error))
                })?,
        };
        let http = reqwest::Client::builder()
            .connect_timeout(timeouts.attempt())
            .timeout(timeouts.attempt())
            .user_agent("docnook-store")
            .build()
            .map_err(|error| {
                ConnectError::Place(LocationError::new(LocationErrorKind::Other, error))
            })?;
        let location = Self {
            http,
            base: place
                .endpoint
                .as_deref()
                .unwrap_or(DEFAULT_ENDPOINT)
                .trim_end_matches('/')
                .to_owned(),
            bucket: place.bucket,
            keys: Keys::new(place.prefix),
            credentials,
            timeouts,
        };
        let info = location
            .bucket_info()
            .await
            .map_err(|settled| ConnectError::Place(settled.into_error()))?;
        if info.versioning.and_then(|v| v.enabled) == Some(true) {
            return Err(ConnectError::VersionsKept);
        }
        let retained = info
            .soft_delete_policy
            .and_then(|policy| policy.retention)
            .is_some_and(|seconds| seconds.int() != Some(0));
        if retained {
            return Err(ConnectError::SoftDeleteKept);
        }
        Ok(location)
    }

    // ---- the calls of the API ----

    fn bucket_url(&self) -> String {
        format!("{}/storage/v1/b/{}", self.base, enc(&self.bucket))
    }

    fn object_url(&self, key: &str) -> String {
        format!("{}/o/{}", self.bucket_url(), enc(key))
    }

    async fn auth(&self) -> Result<HeaderMap, Settled> {
        match self.credentials.headers(Extensions::new()).await {
            Ok(CacheableResource::New { data, .. }) => Ok(data),
            // Only answered to a caller that holds an entity tag, which this one never does.
            Ok(CacheableResource::NotModified) => Ok(HeaderMap::new()),
            // Credentials that could not be had this time may be had later; others are refused.
            Err(error) if error.is_transient() => Err(Settled::answered(Answer::Transport, error)),
            Err(error) => Err(Settled::answered(Answer::CredentialsRefused, error)),
        }
    }

    /// Sends one request with the credentials' headers, and gives the answer
    /// when its status says it was done.
    async fn send_once(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Settled> {
        let request = request.headers(self.auth().await?);
        let response = request.send().await.map_err(transport)?;
        let status = response.status().as_u16();
        match form::reply(Answer::Status(status)) {
            Reply::Ok => Ok(response),
            _ => Err(Settled::answered(
                Answer::Status(status),
                HttpStatus(status),
            )),
        }
    }

    /// Sends the request `build` makes, and again, up to [`ROUNDS`] requests in
    /// all, while the answer is one of those that [`form::retryable`] says may
    /// pass, waiting longer between one and the next.
    ///
    /// Only requests that are safe to make again are sent through it, as the
    /// retry strategy of the API has it: reads, and writes that carry a
    /// generation precondition, which every write of this adapter does but the
    /// delete of `delete_bytes`, whose repeat finds nothing (D2). A
    /// request that is made again after it may have been applied marks the
    /// error it ends with ([`Settled::answer_may_be_lost`]), since a
    /// precondition that then fails may be the effect of the request itself.
    async fn send(
        &self,
        build: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Settled> {
        let mut attempt = 0;
        let mut made_again = false;
        loop {
            match self.send_once(build()).await {
                Ok(response) => return Ok(response),
                Err(settled) if settled.retryable() && attempt + 1 < ROUNDS => {
                    made_again = true;
                    backoff(attempt).await;
                    attempt += 1;
                }
                Err(settled) if made_again => return Err(settled.after_retry()),
                Err(settled) => return Err(settled),
            }
        }
    }

    async fn read_body(response: reqwest::Response) -> Result<Bytes, Settled> {
        response.bytes().await.map_err(transport)
    }

    /// `buckets.get`.
    async fn bucket_info(&self) -> Result<BucketInfo, Settled> {
        let url = format!("{}?fields=versioning,softDeletePolicy", self.bucket_url());
        let response = self.send(|| self.http.get(&url)).await?;
        parse(&Self::read_body(response).await?)
    }

    /// `objects.insert`, a media upload. With `create_only`, `ifGenerationMatch=0`
    /// makes the place store only where no live object is.
    async fn upload(&self, key: &str, body: Bytes, create_only: bool) -> Result<(), Settled> {
        let condition = if create_only {
            "&ifGenerationMatch=0"
        } else {
            ""
        };
        let url = format!(
            "{}/upload/storage/v1/b/{}/o?uploadType=media&name={}{condition}",
            self.base,
            enc(&self.bucket),
            enc(key)
        );
        self.send(|| {
            self.http
                .post(&url)
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(body.clone())
        })
        .await
        .map(|_| ())
    }

    /// `objects.get` without the media: the generation and the size.
    async fn meta(&self, key: &str) -> Result<ObjectMeta, Settled> {
        let url = format!("{}?fields=generation,size", self.object_url(key));
        let response = self.send(|| self.http.get(&url)).await?;
        parse(&Self::read_body(response).await?)
    }

    /// `objects.get` with `alt=media`, of the live object or of one generation.
    async fn media(&self, key: &str, generation: Option<&str>) -> Result<Bytes, Settled> {
        let mut url = format!("{}?alt=media", self.object_url(key));
        if let Some(generation) = generation {
            url.push_str("&generation=");
            url.push_str(generation);
        }
        let response = self.send(|| self.http.get(&url)).await?;
        Self::read_body(response).await
    }

    /// `objects.delete` of the live object, or of `generation`, and with
    /// `ifGenerationMatch` only when the live generation is that.
    async fn delete(
        &self,
        key: &str,
        generation: Option<&str>,
        if_match: Option<&str>,
    ) -> Result<(), Settled> {
        let mut url = self.object_url(key);
        let mut sep = '?';
        for (name, value) in [("generation", generation), ("ifGenerationMatch", if_match)] {
            if let Some(value) = value {
                url.push(sep);
                url.push_str(name);
                url.push('=');
                url.push_str(value);
                sep = '&';
            }
        }
        self.send(|| self.http.delete(&url)).await.map(|_| ())
    }

    /// `objects.rewrite` of `from` at `generation` to `to`, which is done only
    /// when `from` still has that generation and nothing live is under `to`; it
    /// is called again with the token the place gives until the place says it is
    /// done.
    async fn rewrite(&self, from: &str, to: &str, generation: &str) -> Result<(), Settled> {
        let mut token: Option<String> = None;
        for _ in 0..REWRITE_STEPS {
            let mut url = format!(
                "{}/rewriteTo/b/{}/o/{}?sourceGeneration={generation}&ifSourceGenerationMatch={generation}&ifGenerationMatch=0",
                self.object_url(from),
                enc(&self.bucket),
                enc(to)
            );
            if let Some(token) = &token {
                url.push_str("&rewriteToken=");
                url.push_str(&enc(token));
            }
            let response = self
                .send(|| {
                    self.http
                        .post(&url)
                        .header(CONTENT_TYPE, "application/json")
                        .body("{}")
                })
                .await?;
            let step: RewriteStep = parse(&Self::read_body(response).await?)?;
            if step.done {
                return Ok(());
            }
            token = Some(
                step.rewrite_token
                    .ok_or_else(|| Settled::missing("rewrite token"))?,
            );
        }
        Err(Settled::failed(
            LocationErrorKind::Other,
            BadAnswer("the rewrite did not finish".to_owned()),
        ))
    }

    /// `objects.list`: every live name under `prefix`, the pages followed to the
    /// end. The order is the place's.
    async fn list(&self, prefix: &str) -> Result<Vec<String>, Settled> {
        let mut names = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut url = format!(
                "{}/o?prefix={}&fields=items(name),nextPageToken",
                self.bucket_url(),
                enc(prefix)
            );
            if let Some(token) = token.take() {
                url.push_str("&pageToken=");
                url.push_str(&enc(&token));
            }
            let response = self.send(|| self.http.get(&url)).await?;
            let page: Listing = parse(&Self::read_body(response).await?)?;
            names.extend(page.items.into_iter().map(|item| item.name));
            match page.next_page_token {
                Some(next) if !next.is_empty() => token = Some(next),
                _ => return Ok(names),
            }
        }
    }

    /// What the name holds, when a set-aside found nothing to take off.
    /// `Ok(None)` when it holds the generation `generation`, which a call that
    /// goes on has to deal with again.
    async fn what_is_there(
        &self,
        key: &str,
        generation: Option<&str>,
    ) -> Result<Option<SetAsideOutcome>, LocationError> {
        match self.meta(key).await {
            Ok(meta) if generation.is_some_and(|g| meta.generation.text() == g) => Ok(None),
            Ok(_) => Ok(Some(SetAsideOutcome::Changed)),
            Err(settled) if settled.reply() == Reply::NotFound => Ok(Some(SetAsideOutcome::Gone)),
            Err(settled) => Err(settled.into_error()),
        }
    }

    /// `upload` of one key that stores only where nothing is, and what came of
    /// it. A conflict is tried once more; a request of the first try that may
    /// have been applied keeps the second try in doubt too.
    async fn put_new(&self, key: &str, bytes: &Bytes) -> Result<Put, Settled> {
        let mut conflicts = 0;
        let mut may_be_lost = false;
        loop {
            match self.upload(key, bytes.clone(), true).await {
                Ok(()) => return Ok(Put::Stored),
                Err(settled) => {
                    may_be_lost |= settled.answer_may_be_lost();
                    match settled.reply() {
                        Reply::PreconditionFailed if may_be_lost => return Ok(Put::Doubtful),
                        Reply::PreconditionFailed => return Ok(Put::Existed),
                        Reply::Conflict if conflicts == 0 => conflicts += 1,
                        _ => return Err(settled),
                    }
                }
            }
        }
    }

    /// Ends a call that took longer than the `operation` of the timeouts.
    async fn bounded<T>(
        &self,
        call: impl Future<Output = Result<T, LocationError>>,
    ) -> Result<T, LocationError> {
        let limit = self.timeouts.operation();
        tokio::time::timeout(limit, call).await.unwrap_or_else(|_| {
            Err(LocationError::new(
                LocationErrorKind::Unavailable,
                CallTimeout(limit),
            ))
        })
    }
}

impl Location for GcsLocation {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        self.bounded(async {
            let key = self.keys.bytes(id);
            match self.put_new(&key, &bytes).await {
                Ok(Put::Stored) => Ok(Created::Created),
                Ok(Put::Existed) => Ok(Created::AlreadyExists),
                // A request that was made again after it may have been applied found
                // the name taken: by this call, or by another. Neither answer is
                // known to be true, so none is given; the bytes are stored in
                // either case, as G3 lists for a call that returns an error.
                Ok(Put::Doubtful) => Err(LocationError::new(
                    LocationErrorKind::Unavailable,
                    AnswerLost,
                )),
                Err(settled) => Err(settled.into_error()),
            }
        })
        .await
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Stored>, LocationError> {
        self.bounded(async {
            let key = self.keys.bytes(id);
            for _ in 0..ROUNDS {
                let generation = match self.meta(&key).await {
                    Ok(meta) => meta.generation.text(),
                    Err(settled) if settled.reply() == Reply::NotFound => return Ok(None),
                    Err(settled) => return Err(settled.into_error()),
                };
                // It goes into the URL of the next request and is the version:
                // only digits are a generation.
                if generation_of(&Version::new(Bytes::from(generation.clone().into_bytes())))
                    .is_none()
                {
                    return Err(LocationError::new(
                        LocationErrorKind::Other,
                        BadAnswer(format!(
                            "the generation {generation:?} is not made of digits"
                        )),
                    ));
                }
                match self.media(&key, Some(&generation)).await {
                    Ok(bytes) => {
                        let version = Version::new(Bytes::from(generation.into_bytes()));
                        return Ok(Some(Stored::new(bytes, version)));
                    }
                    // The name was deleted or written again between the two
                    // requests: look at it again.
                    Err(settled) if settled.reply() == Reply::NotFound => {}
                    Err(settled) => return Err(settled.into_error()),
                }
            }
            Err(LocationError::new(
                LocationErrorKind::Unavailable,
                StillChanging,
            ))
        })
        .await
    }

    async fn size(&self, id: &DocumentId) -> Result<Option<ByteSize>, LocationError> {
        self.bounded(async {
            match self.meta(&self.keys.bytes(id)).await {
                Ok(meta) => {
                    let size = meta
                        .size
                        .as_ref()
                        .and_then(Num::int)
                        .ok_or_else(|| Settled::missing("size").into_error())?;
                    Ok(Some(ByteSize::new(size)))
                }
                Err(settled) if settled.reply() == Reply::NotFound => Ok(None),
                Err(settled) => Err(settled.into_error()),
            }
        })
        .await
    }

    async fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<SetAsideOutcome, LocationError> {
        self.bounded(async {
            let from = self.keys.bytes(id);
            let Some(generation) = generation_of(version) else {
                // No generation of this place looks so, so nothing is taken off.
                return Ok(self
                    .what_is_there(&from, None)
                    .await?
                    .unwrap_or(SetAsideOutcome::Changed));
            };
            let to = self.keys.aside(id, version);
            for _ in 0..ROUNDS {
                match self.rewrite(&from, &to, generation).await {
                    Ok(()) => {}
                    // The aside key is taken, or the name is not as it was read:
                    // the delete below says which.
                    Err(settled) if settled.reply() == Reply::PreconditionFailed => {}
                    Err(settled) if settled.reply() == Reply::Conflict => continue,
                    Err(settled) if settled.reply() == Reply::NotFound => {
                        if let Some(outcome) = self.what_is_there(&from, Some(generation)).await? {
                            return Ok(outcome);
                        }
                        continue;
                    }
                    Err(settled) => return Err(settled.into_error()),
                }
                match self.delete(&from, Some(generation), Some(generation)).await {
                    Ok(()) => return Ok(SetAsideOutcome::Moved),
                    Err(settled) => match settled.reply() {
                        // A delete made again after it may have been applied finds
                        // the generation gone, by this call or by another: neither
                        // `Moved` (S5) nor `Changed` or `Gone` (S3, S4) is known to be
                        // true, so none is given. The bytes are kept under the aside
                        // key, as the method lists for a call that stops midway.
                        Reply::NotFound | Reply::PreconditionFailed
                            if settled.answer_may_be_lost() =>
                        {
                            return Err(LocationError::new(
                                LocationErrorKind::Unavailable,
                                AnswerLost,
                            ));
                        }
                        // Which of the two the place answers for a generation the name
                        // does not hold is not fixed, and neither says what the name
                        // holds: ask the metadata.
                        Reply::NotFound | Reply::PreconditionFailed => {
                            if let Some(outcome) =
                                self.what_is_there(&from, Some(generation)).await?
                            {
                                return Ok(outcome);
                            }
                        }
                        Reply::Conflict => {}
                        _ => return Err(settled.into_error()),
                    },
                }
            }
            Err(LocationError::new(
                LocationErrorKind::Unavailable,
                StillChanging,
            ))
        })
        .await
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        self.bounded(async {
            match self.delete(&self.keys.bytes(id), None, None).await {
                Ok(()) => Ok(()),
                Err(settled) if settled.reply() == Reply::NotFound => Ok(()),
                Err(settled) => Err(settled.into_error()),
            }
        })
        .await
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        self.bounded(async {
            let stored = form::encode(entry)
                .map_err(|error| LocationError::new(LocationErrorKind::Other, error))?;
            let key = self.keys.entry(entry.document(), &stored);
            // The same item that is there already is the entry stored once.
            self.put_new(&key, &Bytes::from(stored))
                .await
                .map(|_| ())
                .map_err(Settled::into_error)
        })
        .await
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        self.bounded(async {
            let names = self
                .list(&self.keys.entries_of(id))
                .await
                .map_err(Settled::into_error)?;
            let mut items = Vec::with_capacity(names.len());
            for name in names {
                // An item that was listed and is gone when it is read is not
                // stored any more and is not counted.
                match self.media(&name, None).await {
                    Ok(bytes) => items.push(form::decode(&bytes)),
                    Err(settled) if settled.reply() == Reply::NotFound => {}
                    Err(settled) => return Err(settled.into_error()),
                }
            }
            Ok(items)
        })
        .await
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        self.bounded(async {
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
        })
        .await
    }
}

#[cfg(test)]
mod emulator_tests;
#[cfg(test)]
mod tests;
