//! A stand-in for a place that speaks the S3 API, in this process, for the
//! tests of the adapters. It is not a store: it keeps what it is given in
//! memory and copies what the documentation of the real places says they do,
//! and the line that copies a behaviour names the page it was copied from.
//!
//! What it is not: a proof that a real place behaves so. Where it differs from
//! the place, only a test against the place can say, and those are not run here.
//!
//! ```text
//! adapter --HTTP, path style--> FakeS3 (axum on 127.0.0.1:<port>)
//!                                  one lock around the state: a request is applied
//!                                  whole, so what is atomic in the place is atomic here
//!   Flavor::Aws   a bucket without versions, with the conditional requests of S3
//!   Flavor::B2    a bucket with versions, without conditional writes
//!   inject(n, fault)   the n-th request from now fails before it is applied (Before),
//!                      after it is applied and before the answer (After), conflicts (Conflict)
//!                      or does not answer (Stall)
//! ```
//!
//! The lists are paged with a small page, so that every test that lists follows
//! a continuation.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use md5::{Digest, Md5};
use tokio::task::JoinHandle;

use crate::Place;
use crate::form::Prefix;

/// The bucket the stand-in serves.
pub(crate) const BUCKET: &str = "docnook-test";

const LAST_MODIFIED: &str = "2026-01-01T00:00:00.000Z";
const NAMESPACE: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// How many entries a page of a list holds.
const PAGE: usize = 2;

/// Which place the stand-in copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flavor {
    /// A bucket of Amazon S3 that keeps no versions, with conditional requests.
    Aws,
    /// A bucket of B2: versions are kept, and the conditional headers of a
    /// write are not honoured.
    B2,
}

/// What goes wrong with one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The request fails (500) before anything is applied.
    Before,
    /// The request is applied, and the answer is a failure (500): the caller
    /// cannot tell it from `Before`.
    After,
    /// The request is answered `409` and not applied.
    Conflict,
    /// The request is not answered.
    Stall,
}

/// One request the stand-in received.
#[derive(Clone, Debug)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) key: String,
    pub(crate) query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
}

impl Seen {
    /// A request as the stand-in of another API logs it: `key` is its path.
    pub(crate) fn new(
        method: String,
        key: String,
        query: Vec<(String, String)>,
        headers: &HeaderMap,
    ) -> Self {
        Self {
            method,
            key,
            query,
            headers: header_list(headers),
        }
    }

    /// The value of the header, by its lowercase name.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The value of the query parameter.
    pub(crate) fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug)]
struct Version {
    id: String,
    body: Bytes,
    marker: bool,
}

#[derive(Debug)]
struct Inner {
    flavor: Flavor,
    /// What `GetBucketVersioning` says, when a test says something else than
    /// the flavor does.
    reported: Option<Option<&'static str>>,
    /// Every key, with its versions from the oldest to the newest. A bucket
    /// without versions holds at most one.
    objects: BTreeMap<String, Vec<Version>>,
    next_version: u64,
    seen: Vec<Seen>,
    plans: Vec<(usize, Fault)>,
}

struct Shared {
    inner: Mutex<Inner>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The stand-in, serving until it is dropped.
pub(crate) struct FakeS3 {
    addr: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Drop for FakeS3 {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeS3 {
    /// Starts a stand-in of `flavor` on a port of this machine.
    pub(crate) async fn start(flavor: Flavor) -> Self {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                flavor,
                reported: None,
                objects: BTreeMap::new(),
                next_version: 1,
                seen: Vec::new(),
                plans: Vec::new(),
            }),
        });
        let app = Router::new()
            .fallback(handle)
            .with_state(Arc::clone(&shared));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port of this machine");
        let addr = listener.local_addr().expect("the address it is bound to");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { addr, shared, task }
    }

    /// The endpoint to give a [`Place`].
    pub(crate) fn endpoint(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// A [`Place`] under `prefix` in the bucket of the stand-in.
    pub(crate) fn place(&self, prefix: &str) -> Place {
        Place::new("us-east-1", BUCKET, Prefix::new(prefix).expect("a prefix"))
            .with_endpoint(self.endpoint())
            .with_credentials("test-key", "test-secret")
    }

    /// Makes `GetBucketVersioning` answer `status` (`None` is a bucket that
    /// never had versioning), whatever the flavor is.
    pub(crate) fn report_versioning(&self, status: Option<&'static str>) {
        self.shared.lock().reported = Some(status);
    }

    /// Makes the `nth` request from now (the next one is the first) go wrong.
    pub(crate) fn inject(&self, nth: usize, fault: Fault) {
        let mut inner = self.shared.lock();
        let at = inner.seen.len() + nth;
        inner.plans.push((at, fault));
    }

    /// Every request received, in order.
    pub(crate) fn requests(&self) -> Vec<Seen> {
        self.shared.lock().seen.clone()
    }

    /// The bytes of the newest live version under `key`.
    pub(crate) fn object(&self, key: &str) -> Option<Bytes> {
        self.shared
            .lock()
            .objects
            .get(key)
            .and_then(|versions| versions.last())
            .filter(|version| !version.marker)
            .map(|version| version.body.clone())
    }

    /// The number of versions and delete markers kept under `key`.
    pub(crate) fn kept(&self, key: &str) -> usize {
        self.shared
            .lock()
            .objects
            .get(key)
            .map_or(0, std::vec::Vec::len)
    }

    /// Every key with a live newest version, in order.
    pub(crate) fn keys(&self) -> Vec<String> {
        self.shared
            .lock()
            .objects
            .iter()
            .filter(|(_, versions)| versions.last().is_some_and(|v| !v.marker))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Puts an object under `key` directly, as the place would hold one that
    /// something else wrote. In a bucket with versions it is another version.
    pub(crate) fn plant(&self, key: &str, body: &[u8]) {
        let mut inner = self.shared.lock();
        inner.store(key, Bytes::copy_from_slice(body));
    }

    /// Adds a delete marker on top of `key`, as a delete that names no version
    /// does in a bucket with versions.
    pub(crate) fn mark_deleted(&self, key: &str) {
        let mut inner = self.shared.lock();
        let id = format!("v{:06}", inner.next_version);
        inner.next_version += 1;
        inner
            .objects
            .entry(key.to_owned())
            .or_default()
            .push(Version {
                id,
                body: Bytes::new(),
                marker: true,
            });
    }
}

fn etag_of(body: &[u8]) -> String {
    format!("\"{}\"", hex::encode(Md5::digest(body)))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(crate) fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let Some(pair) = bytes.get(at + 1..at + 3)
            && let Ok(byte) = u8::from_str_radix(&String::from_utf8_lossy(pair), 16)
        {
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What the stand-in answers.
struct Answer {
    status: StatusCode,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn new(status: u16) -> Self {
        Self {
            status: StatusCode::from_u16(status).expect("a status"),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    fn xml(mut self, body: String) -> Self {
        self.headers
            .push(("content-type", "application/xml".into()));
        self.body = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>{body}").into_bytes();
        self
    }

    /// An error of the API, with its code.
    fn error(status: u16, code: &str) -> Self {
        Self::new(status).xml(format!(
            "<Error><Code>{code}</Code><Message>{code}</Message><RequestId>fake</RequestId></Error>"
        ))
    }
}

impl Inner {
    fn newest(&self, key: &str) -> Option<&Version> {
        self.objects
            .get(key)
            .and_then(|versions| versions.last())
            .filter(|version| !version.marker)
    }

    /// Writes `body` under `key` as the flavor does: over what is there for a
    /// bucket without versions, on top of it for one with versions. Returns
    /// the id of the version, which only a bucket with versions has.
    fn store(&mut self, key: &str, body: Bytes) -> String {
        let id = format!("v{:06}", self.next_version);
        self.next_version += 1;
        let version = Version {
            id: id.clone(),
            body,
            marker: false,
        };
        let versions = self.objects.entry(key.to_owned()).or_default();
        if self.flavor == Flavor::Aws {
            versions.clear();
        }
        versions.push(version);
        id
    }

    fn put_headers(&self, mut answer: Answer, body: &[u8], id: &str) -> Answer {
        answer = answer.with("etag", etag_of(body));
        if self.flavor == Flavor::B2 {
            answer = answer.with("x-amz-version-id", id);
        }
        answer
    }

    fn apply(&mut self, method: &Method, request: &Seen, body: &Bytes, bucket: &str) -> Answer {
        if bucket != BUCKET {
            return Answer::error(404, "NoSuchBucket");
        }
        if request.key.is_empty() {
            return match *method {
                Method::GET => self.bucket_get(request),
                _ => Answer::error(405, "MethodNotAllowed"),
            };
        }
        match *method {
            Method::PUT if request.header("x-amz-copy-source").is_some() => self.copy(request),
            Method::PUT => self.put(request, body),
            Method::GET => self.get(request, true),
            Method::HEAD => self.get(request, false),
            Method::DELETE => self.delete(request),
            _ => Answer::error(405, "MethodNotAllowed"),
        }
    }

    // PutObject: https://docs.aws.amazon.com/AmazonS3/latest/API/API_PutObject.html
    // Conditional writes, `If-None-Match: *` stores only when there is no object under the
    // key and answers 412 when there is:
    //   https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html
    // B2 documents no conditional write; its S3-compatible API takes the request and keeps
    // a new version, which is what this does for the B2 flavor:
    //   https://www.backblaze.com/docs/cloud-storage-s3-compatible-api
    fn put(&mut self, request: &Seen, body: &Bytes) -> Answer {
        if self.flavor == Flavor::Aws
            && request.header("if-none-match") == Some("*")
            && self.newest(&request.key).is_some()
        {
            return Answer::error(412, "PreconditionFailed");
        }
        let id = self.store(&request.key, body.clone());
        self.put_headers(Answer::new(200), body, &id)
    }

    // CopyObject: https://docs.aws.amazon.com/AmazonS3/latest/API/API_CopyObject.html
    // - a source that is not there is 404 NoSuchKey;
    // - `x-amz-copy-source-if-match` copies only when the entity tag of the source is that,
    //   and answers 412 when it is not;
    // - `If-None-Match: *` on the request is a condition on the destination: 412 when an
    //   object is already under it.
    // Not implemented for the B2 flavor: no adapter of that place copies.
    fn copy(&mut self, request: &Seen) -> Answer {
        if self.flavor == Flavor::B2 {
            return Answer::error(501, "NotImplemented");
        }
        let source = request.header("x-amz-copy-source").unwrap_or_default();
        let source = decode(source);
        let source = source.trim_start_matches('/');
        let Some((bucket, key)) = source.split_once('/') else {
            return Answer::error(400, "InvalidArgument");
        };
        if bucket != BUCKET {
            return Answer::error(404, "NoSuchBucket");
        }
        let Some(from) = self.newest(key).cloned() else {
            return Answer::error(404, "NoSuchKey");
        };
        if let Some(want) = request.header("x-amz-copy-source-if-match")
            && want != etag_of(&from.body)
        {
            return Answer::error(412, "PreconditionFailed");
        }
        if request.header("if-none-match") == Some("*") && self.newest(&request.key).is_some() {
            return Answer::error(412, "PreconditionFailed");
        }
        let id = self.store(&request.key, from.body.clone());
        let answer = Answer::new(200).xml(format!(
            "<CopyObjectResult><LastModified>{LAST_MODIFIED}</LastModified><ETag>{}</ETag></CopyObjectResult>",
            escape(&etag_of(&from.body))
        ));
        if self.flavor == Flavor::B2 {
            return answer.with("x-amz-version-id", id);
        }
        answer
    }

    // GetObject:  https://docs.aws.amazon.com/AmazonS3/latest/API/API_GetObject.html
    // HeadObject: https://docs.aws.amazon.com/AmazonS3/latest/API/API_HeadObject.html
    // An object that is not there is 404 (a HEAD has no body). `versionId` names one
    // version; without it the newest is read, and a newest that is a delete marker is
    // not found. B2 documents `versionId` on GetObject:
    //   https://www.backblaze.com/docs/cloud-storage-s3-compatible-api
    fn get(&self, request: &Seen, with_body: bool) -> Answer {
        let found = match request.param("versionId") {
            Some(id) if self.flavor == Flavor::B2 => self
                .objects
                .get(&request.key)
                .and_then(|versions| versions.iter().find(|v| v.id == id && !v.marker)),
            _ => self.newest(&request.key),
        };
        let Some(found) = found else {
            return if with_body {
                Answer::error(404, "NoSuchKey")
            } else {
                Answer::new(404)
            };
        };
        let mut answer = self
            .put_headers(Answer::new(200), &found.body, &found.id)
            .with("content-length", found.body.len().to_string())
            .with("last-modified", "Thu, 01 Jan 2026 00:00:00 GMT");
        if with_body {
            answer.body = found.body.to_vec();
        }
        answer
    }

    // DeleteObject: https://docs.aws.amazon.com/AmazonS3/latest/API/API_DeleteObject.html
    // Without a condition the answer is 204 whether or not the object was there. With
    // `If-Match` the object is deleted only when its entity tag is that: 412 when it is
    // another, and 404 when there is no object, since "a concurrent delete request to an
    // object succeeds before a conditional write operation on that object completes, as
    // the object key no longer exists":
    //   https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-deletes.html
    // B2 (versions kept): with `versionId` that one version is deleted and answers 204
    // also when it is not there; without it a delete marker is added:
    //   https://www.backblaze.com/docs/cloud-storage-s3-compatible-api
    fn delete(&mut self, request: &Seen) -> Answer {
        match self.flavor {
            Flavor::Aws => {
                if let Some(want) = request.header("if-match") {
                    match self.newest(&request.key) {
                        None => return Answer::error(404, "NoSuchKey"),
                        Some(found) if want != etag_of(&found.body) => {
                            return Answer::error(412, "PreconditionFailed");
                        }
                        Some(_) => {}
                    }
                }
                self.objects.remove(&request.key);
                Answer::new(204)
            }
            Flavor::B2 => {
                if let Some(id) = request.param("versionId") {
                    if let Some(versions) = self.objects.get_mut(&request.key) {
                        versions.retain(|v| v.id != id);
                        if versions.is_empty() {
                            self.objects.remove(&request.key);
                        }
                    }
                    return Answer::new(204);
                }
                let id = format!("v{:06}", self.next_version);
                self.next_version += 1;
                self.objects
                    .entry(request.key.clone())
                    .or_default()
                    .push(Version {
                        id: id.clone(),
                        body: Bytes::new(),
                        marker: true,
                    });
                Answer::new(204)
                    .with("x-amz-delete-marker", "true")
                    .with("x-amz-version-id", id)
            }
        }
    }

    fn bucket_get(&self, request: &Seen) -> Answer {
        if request.param("versioning").is_some() {
            return self.versioning();
        }
        if request.param("versions").is_some() {
            return self.list_versions(request);
        }
        if request.param("list-type") == Some("2") {
            return self.list(request);
        }
        Answer::error(501, "NotImplemented")
    }

    // GetBucketVersioning: https://docs.aws.amazon.com/AmazonS3/latest/API/API_GetBucketVersioning.html
    // A bucket that never had versioning has no `Status`; one that has is `Enabled` or
    // `Suspended`. B2 buckets keep versions by default, so the B2 flavor answers `Enabled`:
    //   https://www.backblaze.com/docs/cloud-storage-s3-compatible-api
    fn versioning(&self) -> Answer {
        let status = match (self.reported, self.flavor) {
            (Some(status), _) => status,
            (None, Flavor::Aws) => None,
            (None, Flavor::B2) => Some("Enabled"),
        };
        let status = status.map_or_else(String::new, |s| format!("<Status>{s}</Status>"));
        Answer::new(200).xml(format!(
            "<VersioningConfiguration xmlns=\"{NAMESPACE}\">{status}</VersioningConfiguration>"
        ))
    }

    // ListObjectsV2: https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListObjectsV2.html
    // Keys under `prefix` in the order of the keys (UTF-8 binary), a page at a time; a
    // page that is cut says `IsTruncated` and a `NextContinuationToken`, which is given
    // back as `continuation-token` and starts the next page after it. A key whose newest
    // version is a delete marker is not listed.
    fn list(&self, request: &Seen) -> Answer {
        let prefix = request.param("prefix").unwrap_or_default();
        let after = request.param("continuation-token");
        let live: Vec<(&String, &Version)> = self
            .objects
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .filter(|(key, _)| after.is_none_or(|token| key.as_str() > token))
            .filter_map(|(key, versions)| {
                versions
                    .last()
                    .filter(|v| !v.marker)
                    .map(|version| (key, version))
            })
            .collect();
        let truncated = live.len() > PAGE;
        let page = &live[..live.len().min(PAGE)];
        let mut out = format!(
            "<ListBucketResult xmlns=\"{NAMESPACE}\"><Name>{BUCKET}</Name><Prefix>{}</Prefix><KeyCount>{}</KeyCount><MaxKeys>{PAGE}</MaxKeys><IsTruncated>{truncated}</IsTruncated>",
            escape(prefix),
            page.len()
        );
        if truncated && let Some((last, _)) = page.last() {
            let _ = write!(
                out,
                "<NextContinuationToken>{}</NextContinuationToken>",
                escape(last)
            );
        }
        for (key, version) in page {
            let _ = write!(
                out,
                "<Contents><Key>{}</Key><LastModified>{LAST_MODIFIED}</LastModified><ETag>{}</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Contents>",
                escape(key),
                escape(&etag_of(&version.body)),
                version.body.len()
            );
        }
        out.push_str("</ListBucketResult>");
        Answer::new(200).xml(out)
    }

    // ListObjectVersions: https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListObjectVersions.html
    // Every version and delete marker under `prefix`, a page at a time, continued from
    // `key-marker` and `version-id-marker`. S3 lists the newest version of a key first;
    // B2 documents no order, so the B2 flavor lists the oldest first, the other way, to
    // show that nothing depends on it:
    //   https://www.backblaze.com/docs/cloud-storage-s3-compatible-api
    fn list_versions(&self, request: &Seen) -> Answer {
        let prefix = request.param("prefix").unwrap_or_default();
        let mut all: Vec<(&String, &Version, bool)> = Vec::new();
        for (key, versions) in self.objects.iter().filter(|(k, _)| k.starts_with(prefix)) {
            let newest = versions.len().saturating_sub(1);
            let mut ordered: Vec<(usize, &Version)> = versions.iter().enumerate().collect();
            if self.flavor == Flavor::Aws {
                ordered.reverse();
            }
            all.extend(ordered.into_iter().map(|(at, v)| (key, v, at == newest)));
        }
        let start = match (
            request.param("key-marker"),
            request.param("version-id-marker"),
        ) {
            (Some(key), Some(id)) => all
                .iter()
                .position(|(k, v, _)| k.as_str() == key && v.id == id)
                .map_or(0, |at| at + 1),
            (Some(key), None) => all
                .iter()
                .position(|(k, _, _)| k.as_str() > key)
                .unwrap_or(all.len()),
            _ => 0,
        };
        let rest = &all[start..];
        let truncated = rest.len() > PAGE;
        let page = &rest[..rest.len().min(PAGE)];
        let mut out = format!(
            "<ListVersionsResult xmlns=\"{NAMESPACE}\"><Name>{BUCKET}</Name><Prefix>{}</Prefix><MaxKeys>{PAGE}</MaxKeys><IsTruncated>{truncated}</IsTruncated>",
            escape(prefix)
        );
        if truncated && let Some((key, version, _)) = page.last() {
            let _ = write!(
                out,
                "<NextKeyMarker>{}</NextKeyMarker><NextVersionIdMarker>{}</NextVersionIdMarker>",
                escape(key),
                version.id
            );
        }
        for (key, version, latest) in page {
            if version.marker {
                let _ = write!(
                    out,
                    "<DeleteMarker><Key>{}</Key><VersionId>{}</VersionId><IsLatest>{latest}</IsLatest><LastModified>{LAST_MODIFIED}</LastModified></DeleteMarker>",
                    escape(key),
                    version.id
                );
            } else {
                let _ = write!(
                    out,
                    "<Version><Key>{}</Key><VersionId>{}</VersionId><IsLatest>{latest}</IsLatest><LastModified>{LAST_MODIFIED}</LastModified><ETag>{}</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Version>",
                    escape(key),
                    version.id,
                    escape(&etag_of(&version.body)),
                    version.body.len()
                );
            }
        }
        out.push_str("</ListVersionsResult>");
        Answer::new(200).xml(out)
    }
}

fn respond(answer: Answer, with_body: bool) -> Response {
    let mut response = Response::new(if with_body {
        Body::from(answer.body)
    } else {
        Body::empty()
    });
    *response.status_mut() = answer.status;
    for (name, value) in answer.headers {
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

fn seen_of(request: &Request<Body>) -> (String, Seen) {
    let path = decode(request.uri().path());
    let path = path.trim_start_matches('/');
    let (bucket, key) = path.split_once('/').unwrap_or((path, ""));
    let query = request
        .uri()
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect();
    let headers = header_list(request.headers());
    (
        bucket.to_owned(),
        Seen {
            method: request.method().to_string(),
            key: key.to_owned(),
            query,
            headers,
        },
    )
}

fn header_list(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|v| (name.as_str().to_owned(), v.to_owned()))
        })
        .collect()
}

async fn handle(State(shared): State<Arc<Shared>>, request: Request<Body>) -> Response {
    let (bucket, seen) = seen_of(&request);
    let method = request.method().clone();
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    let fault = {
        let mut inner = shared.lock();
        inner.seen.push(seen.clone());
        let number = inner.seen.len();
        inner
            .plans
            .iter()
            .position(|(at, _)| *at == number)
            .map(|at| inner.plans.remove(at).1)
    };
    let with_body = method != Method::HEAD;
    match fault {
        Some(Fault::Before) => return respond(Answer::error(500, "InternalError"), with_body),
        Some(Fault::Conflict) => {
            return respond(Answer::error(409, "ConditionalRequestConflict"), with_body);
        }
        Some(Fault::Stall) => {
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
        Some(Fault::After) | None => {}
    }
    let answer = shared.lock().apply(&method, &seen, &body, &bucket);
    if fault == Some(Fault::After) {
        return respond(Answer::error(500, "InternalError"), with_body);
    }
    respond(answer, with_body)
}
