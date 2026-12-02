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
//!                  done -> Moved   PreconditionFailed -> Changed
//!                  NotFound -> metadata: nothing -> Gone, another generation -> Changed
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
//!   the documentation fixes. The adapter does not rely on it: `NotFound` is
//!   asked of the metadata, which says whether the name holds nothing (`Gone`)
//!   or another generation (`Changed`), as S4 needs.
//! - Reads are of the object as it is now, and the place is strongly consistent
//!   for them (G0).
//!
//! # Limitations
//!
//! - A read is two requests (the metadata and the media), and a name that is
//!   deleted and written between them is read again, up to three times, and
//!   then reported as `Unavailable`.
//! - Calls are not retried by the client, as for
//!   [`AwsS3Location`](crate::s3::AwsS3Location). A request waits at most the
//!   `attempt` of the [`Timeouts`], and a whole call at most the `operation`;
//!   a call that is cut short leaves a state G3 lists.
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
            Err(error) => Err(Settled::answered(Answer::Status(401), error)),
        }
    }

    /// Sends a request with the credentials' headers, and gives the answer
    /// when its status says it was done.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, Settled> {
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

    async fn read_body(response: reqwest::Response) -> Result<Bytes, Settled> {
        response.bytes().await.map_err(transport)
    }

    /// `buckets.get`.
    async fn bucket_info(&self) -> Result<BucketInfo, Settled> {
        let url = format!("{}?fields=versioning,softDeletePolicy", self.bucket_url());
        let response = self.send(self.http.get(url)).await?;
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
        let request = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(body);
        self.send(request).await.map(|_| ())
    }

    /// `objects.get` without the media: the generation and the size.
    async fn meta(&self, key: &str) -> Result<ObjectMeta, Settled> {
        let url = format!("{}?fields=generation,size", self.object_url(key));
        let response = self.send(self.http.get(url)).await?;
        parse(&Self::read_body(response).await?)
    }

    /// `objects.get` with `alt=media`, of the live object or of one generation.
    async fn media(&self, key: &str, generation: Option<&str>) -> Result<Bytes, Settled> {
        let mut url = format!("{}?alt=media", self.object_url(key));
        if let Some(generation) = generation {
            url.push_str("&generation=");
            url.push_str(generation);
        }
        let response = self.send(self.http.get(url)).await?;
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
        self.send(self.http.delete(url)).await.map(|_| ())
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
            let request = self
                .http
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .body("{}");
            let response = self.send(request).await?;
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
            let response = self.send(self.http.get(url)).await?;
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

    /// `upload` of one key that stores only where nothing is: `true` when this
    /// call stored it.
    async fn put_new(&self, key: &str, bytes: &Bytes) -> Result<bool, Settled> {
        let mut conflicts = 0;
        loop {
            match self.upload(key, bytes.clone(), true).await {
                Ok(()) => return Ok(true),
                Err(settled) => match settled.reply() {
                    Reply::PreconditionFailed => return Ok(false),
                    Reply::Conflict if conflicts == 0 => conflicts += 1,
                    _ => return Err(settled),
                },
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
                Ok(true) => Ok(Created::Created),
                Ok(false) => Ok(Created::AlreadyExists),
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
                        Reply::PreconditionFailed => return Ok(SetAsideOutcome::Changed),
                        Reply::NotFound => {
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
