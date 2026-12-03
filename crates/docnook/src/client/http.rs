//! The client of the HTTP surface: [`Client`], which sends the requests and reads the answers
//! with [`reply`](super::reply), and is the only part of the crate that names the HTTP library.

use std::time::Duration;

use docnook_core::api::{
    AddQueryDto, AddedDto, LinkRequestDto, ListDto, RecordDto, RemoveQueryDto, RemovedDto,
    ReportDto, SummariesDto, SummariesQueryDto, UnlinkQueryDto, VerifyRequestDto, from_domain,
};
use docnook_core::app::{PageSize, Start};
use docnook_core::domain::{DocumentId, Level, Reason, Uri};
use reqwest::header::{CONTENT_TYPE, RETRY_AFTER};
use reqwest::redirect::Policy;
use reqwest::{RequestBuilder, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::failure::{DecodeError, Failure, TransportError};
use super::reply::{self, Headers, failure, succeeded};
use super::retrieve::{Document, Limit, Retrieved};
use super::server_url::ServerUrl;
use super::token::Token;
use super::upload::Upload;

/// How long a connection may take to be made.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a read of the body of an answer may wait for the next bytes. There is no limit on
/// the whole transfer: a document that takes long to move is not cut off while it moves. The
/// wait for the head of an answer has no limit here either: the server stores an add or works
/// out a verify before it answers, which can take longer than this, and it ends a request that
/// takes too long itself (its request and verify timeouts).
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The most bytes of a JSON answer that are read: far more than any answer of the surface
/// (a verify of a very large space is the longest), so that a server that does not stop is.
const JSON_LIMIT: u64 = 64 * 1024 * 1024;
/// The most bytes of the body of an error that are read.
const ERROR_LIMIT: u64 = 1024 * 1024;

/// A client of one server, with one token.
///
/// It does not follow a redirect (the token would go with it), does not retry (an add is not
/// idempotent: each one writes an origin), and does not look at the server's version. Each
/// method is one request, and gives the shape of the server's answer or a [`Failure`].
#[derive(Clone, Debug)]
pub struct Client {
    http: reqwest::Client,
    base: ServerUrl,
    token: Token,
}

impl Client {
    /// A client of the server at `base` that sends `token`.
    ///
    /// # Errors
    ///
    /// [`TransportError`] when the HTTP library cannot be set up (its TLS roots, for one).
    pub fn new(base: ServerUrl, token: Token) -> Result<Self, TransportError> {
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .user_agent(concat!(
                env!("CARGO_PKG_NAME"),
                "/",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .map_err(|source| {
                TransportError::caused_by(
                    "the HTTP client could not be set up",
                    source.without_url(),
                )
            })?;
        Ok(Self { http, base, token })
    }

    /// Adds the bytes of `upload` under the id they hash to: `POST /v1/documents/{id}`.
    ///
    /// Not idempotent: each add writes an origin, so a call that is repeated after it timed
    /// out may write two.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn add(&self, upload: Upload) -> Result<AddedDto, Failure> {
        let mut url = self
            .base
            .join(&["v1", "documents", &upload.id.to_string()])
            .map_err(Failure::Connect)?;
        // The names of the parameters are the shape's, which the server reads the query with.
        let query = AddQueryDto {
            size: count(upload.bytes.len()),
            media_type: Some(upload.media_type.as_str().to_owned()),
            file_name: upload
                .file_name
                .as_ref()
                .map(|name| name.as_str().to_owned()),
            origin: from_domain::origin(&upload.origin),
        };
        url.query_pairs_mut().extend_pairs(query.pairs());
        let request = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(upload.bytes);
        self.call(request).await
    }

    /// The bytes of a document, which hash to the id: `GET /v1/documents/{id}`.
    ///
    /// # Errors
    ///
    /// [`Failure`]; [`Failure::Integrity`] when the bytes received are not the document's.
    pub async fn get(&self, id: &DocumentId) -> Result<Document, Failure> {
        let everything = Limit {
            max_bytes: u64::MAX,
            text_only: false,
        };
        match self.get_if(id, everything).await? {
            Retrieved::Bytes(document) => Ok(document),
            Retrieved::Withheld { .. } => Err(Failure::Decode(DecodeError::new(
                "the body was left unread although no limit was set",
            ))),
        }
    }

    /// The bytes of a document when they are worth reading: `GET /v1/documents/{id}` is
    /// always sent, so that a document that is not there, was removed or is damaged is told
    /// as [`get`](Self::get) tells it. A success is told by its `Content-Type` and
    /// `Content-Length` before the body is read: a body that `limit` says is not wanted, or
    /// that says it is too long, is dropped unread and the answer is [`Retrieved::Withheld`].
    /// A body that is read is read up to `limit.max_bytes` and no more, so that one with no
    /// `Content-Length`, or with a false one, is not read in whole; one that is longer is
    /// [`Retrieved::Withheld`] as well. What is read is checked against the id.
    ///
    /// Which media types are text is [`is_text_media`](super::is_text_media)'s to say; this
    /// decides only by the size.
    ///
    /// # Errors
    ///
    /// [`Failure`], as for [`get`](Self::get).
    pub async fn get_if(&self, id: &DocumentId, limit: Limit) -> Result<Retrieved, Failure> {
        let url = self
            .base
            .join(&["v1", "documents", &id.to_string()])
            .map_err(Failure::Connect)?;
        let response = self.send(self.http.get(url)).await?;
        let status = response.status().as_u16();
        let headers = headers_of(&response);
        if !succeeded(status) {
            // An error longer than a client reads is not an error of the server's, and
            // is told as one that has no body.
            let body = read_within(response, ERROR_LIMIT)
                .await?
                .unwrap_or_default();
            return Err(failure(status, &headers, &body));
        }
        let media_type = reply::media_type_of(&headers).map_err(Failure::Decode)?;
        let length = response.content_length();
        if limit.withholds(&media_type, length) {
            // The body is not read; dropping the response closes the connection.
            drop(response);
            return Ok(Retrieved::Withheld {
                media_type,
                size: length,
            });
        }
        let Some(bytes) = read_within(response, limit.max_bytes).await? else {
            return Ok(Retrieved::Withheld {
                media_type,
                size: length,
            });
        };
        let document = checked(id, Document { media_type, bytes }).await?;
        Ok(Retrieved::Bytes(document))
    }

    /// What is known of a document: `GET /v1/documents/{id}/record`.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn record(&self, id: &DocumentId) -> Result<RecordDto, Failure> {
        let url = self
            .base
            .join(&["v1", "documents", &id.to_string(), "record"])
            .map_err(Failure::Connect)?;
        self.call(self.http.get(url)).await
    }

    /// The documents of the space: `GET /v1/documents`.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn list(&self) -> Result<ListDto, Failure> {
        let url = self
            .base
            .join(&["v1", "documents"])
            .map_err(Failure::Connect)?;
        self.call(self.http.get(url)).await
    }

    /// One page of the documents of the space, each with its state, conflicts and
    /// completeness: `GET /v1/summaries`. A page of up to `size` documents is read from
    /// `start`, and `next` of the answer says where the following page starts, or that there is
    /// none. A server that has no such path, because it is older than this client, answers as
    /// a path it has not: [`Failure::NoRoute`] or, when the answer is not the server's, a
    /// [`Failure::Unknown`] with the status.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn summaries(&self, start: &Start, size: PageSize) -> Result<SummariesDto, Failure> {
        let mut url = self
            .base
            .join(&["v1", "summaries"])
            .map_err(Failure::Connect)?;
        let query = SummariesQueryDto {
            after: match start {
                Start::First => None,
                Start::After(id) => Some(id.to_string()),
            },
            limit: Some(size.get()),
        };
        url.query_pairs_mut().extend_pairs(query.pairs());
        self.call(self.http.get(url)).await
    }

    /// Attaches a link: `POST /v1/documents/{id}/links`. Not idempotent: each call writes an
    /// entry.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn link(&self, id: &DocumentId, uri: &Uri) -> Result<RecordDto, Failure> {
        let url = self
            .base
            .join(&["v1", "documents", &id.to_string(), "links"])
            .map_err(Failure::Connect)?;
        let body = encoded(&LinkRequestDto {
            uri: uri.as_str().to_owned(),
        })?;
        let request = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        self.call(request).await
    }

    /// Takes a link off: `DELETE /v1/documents/{id}/links`. A link that is not there still
    /// writes an entry.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn unlink(&self, id: &DocumentId, uri: &Uri) -> Result<RecordDto, Failure> {
        let mut url = self
            .base
            .join(&["v1", "documents", &id.to_string(), "links"])
            .map_err(Failure::Connect)?;
        let query = UnlinkQueryDto {
            uri: uri.as_str().to_owned(),
        };
        url.query_pairs_mut().extend_pairs(query.pairs());
        self.call(self.http.delete(url)).await
    }

    /// Removes a document: `DELETE /v1/documents/{id}`. The token must be one that may delete.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn remove(&self, id: &DocumentId, reason: &Reason) -> Result<RemovedDto, Failure> {
        let mut url = self
            .base
            .join(&["v1", "documents", &id.to_string()])
            .map_err(Failure::Connect)?;
        let query = RemoveQueryDto {
            reason: reason.as_str().to_owned(),
        };
        url.query_pairs_mut().extend_pairs(query.pairs());
        self.call(self.http.delete(url)).await
    }

    /// Verifies the space at `level`, and moves nothing: `POST /v1/verify`.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn verify(&self, level: &Level) -> Result<ReportDto, Failure> {
        self.verifying(level, false).await
    }

    /// Verifies the space at `level`, and sets aside the bytes a read proves corrupt:
    /// `POST /v1/verify`. The token must be one that may delete.
    ///
    /// # Errors
    ///
    /// [`Failure`].
    pub async fn set_aside(&self, level: &Level) -> Result<ReportDto, Failure> {
        self.verifying(level, true).await
    }

    async fn verifying(&self, level: &Level, set_aside: bool) -> Result<ReportDto, Failure> {
        let url = self
            .base
            .join(&["v1", "verify"])
            .map_err(Failure::Connect)?;
        let body = encoded(&VerifyRequestDto {
            level: from_domain::level(level),
            set_aside,
        })?;
        let request = self
            .http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        self.call(request).await
    }

    /// Sends the request with the token.
    async fn send(&self, request: RequestBuilder) -> Result<Response, Failure> {
        request
            .bearer_auth(self.token.expose())
            .send()
            .await
            .map_err(transport)
    }

    /// One request whose answer is a JSON shape.
    async fn call<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T, Failure> {
        let response = self.send(request).await?;
        let status = response.status().as_u16();
        let headers = headers_of(&response);
        let limit = if succeeded(status) {
            JSON_LIMIT
        } else {
            ERROR_LIMIT
        };
        let Some(body) = read_within(response, limit).await? else {
            if succeeded(status) {
                return Err(Failure::Decode(DecodeError::new(
                    "the answer is longer than a client reads",
                )));
            }
            // An error longer than a client reads is not an error of the server's, and is
            // told by its status as one that has no body, as `get_if` tells it.
            return Err(failure(status, &headers, &[]));
        };
        reply::reply(status, &headers, &body)
    }
}

/// The failure of the exchange, told by whether it was the time that ran out.
fn transport(error: reqwest::Error) -> Failure {
    let timed_out = error.is_timeout();
    let source = error.without_url();
    if timed_out {
        Failure::TimedOut(TransportError::caused_by(
            "the server did not answer in time",
            source,
        ))
    } else {
        Failure::Connect(TransportError::caused_by(
            "the exchange with the server failed",
            source,
        ))
    }
}

/// The headers `reply` reads. A header that is not text is as if it was not there.
fn headers_of(response: &Response) -> Headers {
    let text = |name| match response.headers().get(name) {
        Some(value) => match value.to_str() {
            Ok(text) => Some(text.to_owned()),
            Err(_) => None,
        },
        None => None,
    };
    Headers {
        content_type: text(CONTENT_TYPE),
        retry_after: text(RETRY_AFTER),
    }
}

/// The body, read up to `limit` bytes: `None` when it is longer, at the byte that makes it so.
/// A read that waits more than [`READ_TIMEOUT`] for the next bytes is given up.
async fn read_within(mut response: Response, limit: u64) -> Result<Option<Vec<u8>>, Failure> {
    let mut body = Vec::new();
    let mut read: u64 = 0;
    while let Some(chunk) = tokio::time::timeout(READ_TIMEOUT, response.chunk())
        .await
        .map_err(|_elapsed| {
            Failure::TimedOut(TransportError::new("the server stopped sending the answer"))
        })?
        .map_err(transport)?
    {
        read = read.saturating_add(count(chunk.len()));
        if read > limit {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

/// A length as a number of bytes. A length that does not fit is as long as can be said.
fn count(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

/// The document whose bytes hash to `id`, hashed where blocking is allowed.
async fn checked(id: &DocumentId, document: Document) -> Result<Document, Failure> {
    let (actual, document) =
        tokio::task::spawn_blocking(move || (DocumentId::digest(&document.bytes), document))
            .await
            .map_err(|source| {
                Failure::Decode(DecodeError::caused_by(
                    "the bytes received could not be hashed",
                    source,
                ))
            })?;
    if actual == *id {
        Ok(document)
    } else {
        Err(Failure::Integrity {
            expected: id.clone(),
            actual,
        })
    }
}

/// The JSON of a request.
fn encoded<T: Serialize>(value: &T) -> Result<Vec<u8>, Failure> {
    serde_json::to_vec(value).map_err(|source| {
        Failure::Decode(DecodeError::caused_by(
            "the request could not be written",
            source,
        ))
    })
}
