//! A stand-in for the JSON API of Google Cloud Storage, in this process, for the
//! tests of the GCS adapter. It is not a store: it keeps what it is given in
//! memory and copies what the documentation of the API says, and the line that
//! copies a behaviour names the page it was copied from.
//!
//! What it is not: a proof that a real bucket behaves so. Where it differs, only
//! a test against the place can say.
//!
//! It serves a bucket without versions and without soft delete, so a name holds
//! at most one live generation. The same fault injection as the stand-in of S3
//! applies (`Fault`): the n-th request from now fails before it is applied, after
//! it is applied and before the answer, conflicts, or is not answered.
//!
//! The lists are paged with a small page, so that every test that lists follows
//! a page token.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, Method, Request, StatusCode};
use axum::response::Response;
use bytes::Bytes;
use serde_json::json;
use tokio::task::JoinHandle;

use crate::fake_s3::{Fault, Seen, decode};
use crate::form::Prefix;
use crate::gcs::GcsPlace;

/// The bucket the stand-in serves.
pub(crate) const BUCKET: &str = "docnook-test";

/// How many names a page of a list holds.
const PAGE: usize = 2;

#[derive(Debug)]
struct Object {
    generation: u64,
    body: Bytes,
}

#[derive(Debug)]
struct Inner {
    /// What `buckets.get` says about versioning and soft delete, when a test says
    /// something else than "off" and "0".
    versioning: bool,
    soft_delete_seconds: u64,
    /// A generation that the metadata of an object says instead of its own, as
    /// an answer that is not what the API says.
    odd_generation: Option<String>,
    /// Whether a named generation that is not the live one, or a name with no
    /// live object, is answered 412 and not 404 by a delete and a rewrite.
    gone_is_412: bool,
    objects: BTreeMap<String, Object>,
    next_generation: u64,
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
pub(crate) struct FakeGcs {
    addr: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Drop for FakeGcs {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeGcs {
    pub(crate) async fn start() -> Self {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                versioning: false,
                soft_delete_seconds: 0,
                odd_generation: None,
                gone_is_412: false,
                objects: BTreeMap::new(),
                next_generation: 1_700_000_000_000_001,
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

    /// The endpoint to give a [`GcsPlace`].
    pub(crate) fn endpoint(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// A [`GcsPlace`] under `prefix` in the bucket of the stand-in, without credentials.
    pub(crate) fn place(&self, prefix: &str) -> GcsPlace {
        GcsPlace::new(BUCKET, Prefix::new(prefix).expect("a prefix"))
            .with_endpoint(self.endpoint())
            .anonymous()
    }

    /// Makes a delete and a rewrite that name a generation the name does not
    /// hold (or that find no object) answer 412 and not 404: the other way the
    /// documentation allows, since it does not say which of the two comes first.
    pub(crate) fn answer_412_for_a_generation_that_is_gone(&self) {
        self.shared.lock().gone_is_412 = true;
    }

    /// Makes the metadata of every object say `generation` as its generation.
    pub(crate) fn report_generation(&self, generation: &str) {
        self.shared.lock().odd_generation = Some(generation.to_owned());
    }

    /// Makes `buckets.get` say the bucket keeps versions, and what its soft
    /// delete retention is.
    pub(crate) fn report_bucket(&self, versioning: bool, soft_delete_seconds: u64) {
        let mut inner = self.shared.lock();
        inner.versioning = versioning;
        inner.soft_delete_seconds = soft_delete_seconds;
    }

    /// Makes the `nth` request from now (the next one is the first) go wrong.
    pub(crate) fn inject(&self, nth: usize, fault: Fault) {
        let mut inner = self.shared.lock();
        let at = inner.seen.len() + nth;
        inner.plans.push((at, fault));
    }

    /// Makes `count` requests in a row, from the `nth` from now, go wrong the
    /// same way: what a request that is made again after each of them sees.
    pub(crate) fn inject_run(&self, nth: usize, count: usize, fault: Fault) {
        for offset in 0..count {
            self.inject(nth + offset, fault);
        }
    }

    /// Makes the requests from the `nth` from now go wrong as many times as the
    /// adapter makes a request in all for one operation, so that the call that
    /// made the `nth` request stops there.
    pub(crate) fn stop_at(&self, nth: usize, fault: Fault) {
        self.inject_run(nth, crate::settled::ROUNDS, fault);
    }

    /// Every request received, in order. The `key` of each is its path.
    pub(crate) fn requests(&self) -> Vec<Seen> {
        self.shared.lock().seen.clone()
    }

    /// The bytes of the live object under `name`.
    pub(crate) fn object(&self, name: &str) -> Option<Bytes> {
        self.shared
            .lock()
            .objects
            .get(name)
            .map(|object| object.body.clone())
    }

    /// The generation of the live object under `name`.
    pub(crate) fn generation(&self, name: &str) -> Option<u64> {
        self.shared
            .lock()
            .objects
            .get(name)
            .map(|object| object.generation)
    }

    /// Every live name, in order.
    pub(crate) fn names(&self) -> Vec<String> {
        self.shared.lock().objects.keys().cloned().collect()
    }

    /// Puts an object under `name` directly, as something else that wrote to
    /// the bucket would.
    pub(crate) fn plant(&self, name: &str, body: &[u8]) {
        self.shared.lock().store(name, Bytes::copy_from_slice(body));
    }
}

/// What the stand-in answers.
struct Answer {
    status: StatusCode,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn json(status: u16, value: &serde_json::Value) -> Self {
        Self {
            status: StatusCode::from_u16(status).expect("a status"),
            headers: vec![("content-type", "application/json".to_owned())],
            body: serde_json::to_vec(value).expect("a JSON value"),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status: StatusCode::from_u16(status).expect("a status"),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// An error of the API.
    fn error(status: u16, reason: &str) -> Self {
        Self::json(
            status,
            &json!({"error": {"code": status, "message": reason, "errors": [{"reason": reason}]}}),
        )
    }
}

/// One request, taken apart.
struct Call<'a> {
    method: &'a Method,
    segments: Vec<String>,
    query: &'a [(String, String)],
    body: &'a Bytes,
}

impl Call<'_> {
    fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// A number given as a parameter; `None` when it is not given, `Err` when it
    /// is not a number.
    fn number(&self, name: &str) -> Result<Option<u64>, Answer> {
        self.param(name)
            .map(|text| {
                text.parse::<u64>()
                    .map_err(|_| Answer::error(400, "invalid"))
            })
            .transpose()
    }
}

fn resource(name: &str, object: &Object) -> serde_json::Value {
    json!({
        "kind": "storage#object",
        "bucket": BUCKET,
        "name": name,
        "generation": object.generation.to_string(),
        "size": object.body.len().to_string(),
    })
}

impl Inner {
    /// Writes `body` under `name` as a new generation, over what is live.
    fn store(&mut self, name: &str, body: Bytes) -> u64 {
        let generation = self.next_generation;
        self.next_generation += 1;
        self.objects
            .insert(name.to_owned(), Object { generation, body });
        generation
    }

    fn apply(&mut self, call: &Call<'_>) -> Answer {
        let segments: Vec<&str> = call.segments.iter().map(String::as_str).collect();
        match (call.method.as_str(), segments.as_slice()) {
            ("GET", ["storage", "v1", "b", bucket]) if *bucket == BUCKET => self.bucket(),
            ("GET", ["storage", "v1", "b", bucket, "o"]) if *bucket == BUCKET => self.list(call),
            ("GET", ["storage", "v1", "b", bucket, "o", name]) if *bucket == BUCKET => {
                self.get(call, name)
            }
            ("DELETE", ["storage", "v1", "b", bucket, "o", name]) if *bucket == BUCKET => {
                self.delete(call, name)
            }
            ("POST", ["upload", "storage", "v1", "b", bucket, "o"]) if *bucket == BUCKET => {
                self.insert(call)
            }
            (
                "POST",
                [
                    "storage",
                    "v1",
                    "b",
                    bucket,
                    "o",
                    from,
                    "rewriteTo",
                    "b",
                    to_bucket,
                    "o",
                    to,
                ],
            ) if *bucket == BUCKET && *to_bucket == BUCKET => self.rewrite(call, from, to),
            _ => Answer::error(404, "notFound"),
        }
    }

    // buckets.get: https://cloud.google.com/storage/docs/json_api/v1/buckets/get
    // `versioning.enabled` and `softDeletePolicy.retentionDurationSeconds` (an int64, which
    // the API writes as text) are what the adapter reads.
    fn bucket(&self) -> Answer {
        Answer::json(
            200,
            &json!({
                "kind": "storage#bucket",
                "name": BUCKET,
                "versioning": {"enabled": self.versioning},
                "softDeletePolicy": {"retentionDurationSeconds": self.soft_delete_seconds.to_string()},
            }),
        )
    }

    // objects.insert, a media upload: https://cloud.google.com/storage/docs/json_api/v1/objects/insert
    // The object is stored under `name` and gets a new generation. `ifGenerationMatch=0` is a
    // precondition that the request succeeds only when there is no live object under the name,
    // and `ifGenerationMatch=N` only when the live generation is N; otherwise 412:
    //   https://cloud.google.com/storage/docs/request-preconditions
    fn insert(&mut self, call: &Call<'_>) -> Answer {
        let Some(name) = call.param("name") else {
            return Answer::error(400, "required");
        };
        let want = match call.number("ifGenerationMatch") {
            Ok(want) => want,
            Err(answer) => return answer,
        };
        if let Some(want) = want
            && want != self.objects.get(name).map_or(0, |object| object.generation)
        {
            return Answer::error(412, "conditionNotMet");
        }
        let generation = self.store(name, call.body.clone());
        match self.objects.get(name) {
            Some(object) if object.generation == generation => {
                Answer::json(200, &resource(name, object))
            }
            _ => Answer::error(500, "backendError"),
        }
    }

    // objects.get: https://cloud.google.com/storage/docs/json_api/v1/objects/get
    // Without `alt=media` the metadata of the object, with it the bytes; `generation` names the
    // generation to read, and one that is not live (there are no versions here) is 404, as is a
    // name that has no object. The generation of what is sent is in `x-goog-generation`.
    fn get(&self, call: &Call<'_>, name: &str) -> Answer {
        let asked = match call.number("generation") {
            Ok(asked) => asked,
            Err(answer) => return answer,
        };
        let Some(object) = self.objects.get(name) else {
            return Answer::error(404, "notFound");
        };
        if asked.is_some_and(|generation| generation != object.generation) {
            return Answer::error(404, "notFound");
        }
        let mut answer = if call.param("alt") == Some("media") {
            Answer {
                status: StatusCode::OK,
                headers: vec![("content-type", "application/octet-stream".to_owned())],
                body: object.body.to_vec(),
            }
        } else {
            let mut meta = resource(name, object);
            if let Some(odd) = &self.odd_generation {
                meta["generation"] = json!(odd);
            }
            Answer::json(200, &meta)
        };
        answer
            .headers
            .push(("x-goog-generation", object.generation.to_string()));
        answer
    }

    /// The answer for a name, or a generation of it, that is not there: 404, or
    /// 412 when the stand-in is told so and a generation was named.
    fn gone(&self, generation_named: bool) -> Answer {
        if self.gone_is_412 && generation_named {
            Answer::error(412, "conditionNotMet")
        } else {
            Answer::error(404, "notFound")
        }
    }

    // objects.delete: https://cloud.google.com/storage/docs/json_api/v1/objects/delete
    // Deletes the live object, or the one of `generation`; a name with no such object is 404.
    // `ifGenerationMatch=N` is a precondition on the live generation: 412 when it is another.
    // The documentation does not say which is checked first when the generation asked for is
    // not live and a precondition would fail too; this stand-in answers 404 first (or 412, when
    // it is told to), which is the harder case for an adapter that wants to tell a name that
    // holds another generation from one that holds nothing.
    fn delete(&mut self, call: &Call<'_>, name: &str) -> Answer {
        let (asked, want) = match (call.number("generation"), call.number("ifGenerationMatch")) {
            (Ok(asked), Ok(want)) => (asked, want),
            (Err(answer), _) | (_, Err(answer)) => return answer,
        };
        let Some(live) = self.objects.get(name).map(|object| object.generation) else {
            return self.gone(asked.is_some());
        };
        if asked.is_some_and(|generation| generation != live) {
            return self.gone(true);
        }
        if want.is_some_and(|generation| generation != live) {
            return Answer::error(412, "conditionNotMet");
        }
        self.objects.remove(name);
        Answer::empty(204)
    }

    // objects.rewrite: https://cloud.google.com/storage/docs/json_api/v1/objects/rewrite
    // Copies the source to the destination. `sourceGeneration` names the source generation (404
    // when the source is not that); `ifSourceGenerationMatch` is a precondition on it and
    // `ifGenerationMatch` one on the destination (0: no live object under it), 412 when not met.
    // A rewrite may take several calls: the answer says `done: false` with a `rewriteToken`, and
    // the call is made again with that token. This stand-in always takes two, and checks the
    // preconditions on each, as the place does for each call.
    fn rewrite(&mut self, call: &Call<'_>, from: &str, to: &str) -> Answer {
        let (source_generation, source_match, dest_match) = match (
            call.number("sourceGeneration"),
            call.number("ifSourceGenerationMatch"),
            call.number("ifGenerationMatch"),
        ) {
            (Ok(a), Ok(b), Ok(c)) => (a, b, c),
            (Err(answer), _, _) | (_, Err(answer), _) | (_, _, Err(answer)) => return answer,
        };
        let Some(source) = self.objects.get(from) else {
            return self.gone(source_generation.is_some());
        };
        if source_generation.is_some_and(|generation| generation != source.generation) {
            return self.gone(true);
        }
        if source_match.is_some_and(|generation| generation != source.generation) {
            return Answer::error(412, "conditionNotMet");
        }
        let live_destination = self.objects.get(to).map_or(0, |object| object.generation);
        if dest_match.is_some_and(|generation| generation != live_destination) {
            return Answer::error(412, "conditionNotMet");
        }
        let token = format!("step-{}", source.generation);
        match call.param("rewriteToken") {
            None => Answer::json(
                200,
                &json!({
                    "kind": "storage#rewriteResponse",
                    "done": false,
                    "rewriteToken": token,
                    "totalBytesRewritten": "0",
                    "objectSize": source.body.len().to_string(),
                }),
            ),
            Some(given) if given == token => {
                let body = source.body.clone();
                self.store(to, body);
                let size = self.objects.get(to).map_or(0, |o| o.body.len());
                Answer::json(
                    200,
                    &json!({
                        "kind": "storage#rewriteResponse",
                        "done": true,
                        "totalBytesRewritten": size.to_string(),
                        "objectSize": size.to_string(),
                        "resource": self.objects.get(to).map(|o| resource(to, o)),
                    }),
                )
            }
            Some(_) => Answer::error(400, "invalid"),
        }
    }

    // objects.list: https://cloud.google.com/storage/docs/json_api/v1/objects/list
    // The live names that start with `prefix`, in order, a page at a time; a page that is cut
    // has a `nextPageToken`, which is given back as `pageToken` and starts the next page after
    // the name it holds. There are no versions, so only live objects are listed.
    fn list(&self, call: &Call<'_>) -> Answer {
        let prefix = call.param("prefix").unwrap_or_default();
        let after = call.param("pageToken");
        let found: Vec<(&String, &Object)> = self
            .objects
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .filter(|(name, _)| after.is_none_or(|token| name.as_str() > token))
            .collect();
        let page = &found[..found.len().min(PAGE)];
        let items: Vec<serde_json::Value> = page
            .iter()
            .map(|(name, object)| resource(name, object))
            .collect();
        let mut body = json!({"kind": "storage#objects", "items": items});
        if found.len() > PAGE
            && let Some((last, _)) = page.last()
        {
            body["nextPageToken"] = json!(last);
        }
        Answer::json(200, &body)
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

fn query_of(request: &Request<Body>) -> Vec<(String, String)> {
    request
        .uri()
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

async fn handle(State(shared): State<Arc<Shared>>, request: Request<Body>) -> Response {
    let method = request.method().clone();
    let query = query_of(&request);
    // The segments are split before they are decoded: a name has its `/` as `%2F`.
    let path = request.uri().path().trim_start_matches('/').to_owned();
    let segments: Vec<String> = path.split('/').map(decode).collect();
    let seen = Seen::new(
        method.to_string(),
        decode(&path),
        query.clone(),
        request.headers(),
    );
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    let fault = {
        let mut inner = shared.lock();
        inner.seen.push(seen);
        let number = inner.seen.len();
        inner
            .plans
            .iter()
            .position(|(at, _)| *at == number)
            .map(|at| inner.plans.remove(at).1)
    };
    match fault {
        Some(Fault::Before) => return respond(Answer::error(500, "backendError"), true),
        Some(Fault::Conflict) => return respond(Answer::error(409, "conflict"), true),
        Some(Fault::Stall) => tokio::time::sleep(Duration::from_secs(3600)).await,
        Some(Fault::After) | None => {}
    }
    let call = Call {
        method: &method,
        segments,
        query: &query,
        body: &body,
    };
    let answer = shared.lock().apply(&call);
    if fault == Some(Fault::After) {
        return respond(Answer::error(500, "backendError"), true);
    }
    respond(answer, true)
}
