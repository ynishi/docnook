//! The client of the HTTP surface of `docnook-server`: what the command and the MCP server
//! of this crate talk to the server with, and what a program that only wants to talk to a
//! server can use by itself (`default-features = false, features = ["client"]`).
//!
//! ```text
//!   Upload ──> Client ──HTTP──> docnook-server
//!                │
//!                └─ reply(status, headers, body) ──> the DTO of docnook_core::api, or a Failure
//! ```
//!
//! - [`Client`] sends one request for each method and gives the shape of the answer
//!   (`docnook_core::api`) or a [`Failure`]. It does not follow a redirect, because the token
//!   would go with it, and does not retry, because an add is not idempotent (each one writes
//!   an origin entry). A connection that cannot be made is given up after 10 seconds, and a
//!   read of the body of an answer that waits for more than 60 seconds for the next bytes is;
//!   there is no limit on the whole transfer, so that a large document is not cut off while it
//!   moves, and none on the wait for the head of an answer, which comes only when the server
//!   has stored an add or finished a verify (the server ends a request that takes too long).
//! - [`Token`] holds the bearer token and never shows it. [`ServerUrl`] holds the address and
//!   admits only one a token may be sent to.
//! - [`reply`] is the one place that says what the server's answer is: a pure function of
//!   the status, the two headers it reads and the body, so that every row of the server's
//!   table is tested as a value. [`Failure`] is a sum with a variant for each kind of answer.
//! - [`Upload`] is the bytes of an add with the id they hash to. The file is read once and
//!   the id and the request are made from that reading, so a file that changes meanwhile is
//!   not sent under another's name.
//! - [`is_text_media`] and [`classify`] say whether a document is text. `Client::get_if` reads
//!   a body only when it is wanted, for a tool that does not want to carry a PDF in its answer.
//!
//! # Who decides what
//!
//! | decision | owner |
//! |---|---|
//! | what an answer of the server is | [`reply`] |
//! | whether received bytes are the document asked for | [`Client::get`] and [`Client::get_if`] (the id of the bytes, [`DocumentId::digest`](docnook_core::domain::DocumentId::digest)) |
//! | whether a media type is one of text | [`is_text_media`] |
//! | whether a body is text | [`classify`] |
//! | whether a body is read | [`Client::get_if`] (the size; the kind is [`is_text_media`]'s) |
//! | which token, which address | [`Token`], [`ServerUrl::parse`] |
//! | the default media type of an add | [`Upload`] |
//! | what a call says of an add (media type, file name, origin), from its text | [`Meta::from_parts`] |
//! | what level a call names | [`level`] |
//! | what document an answer names | [`named_document`] |
//! | where the next page starts, which is after the start of the page before | [`next_start`] |
//! | the names of the parameters of a query | `docnook_core::api::query` (made by [`Client`], read by the server) |
//!
//! # Security
//!
//! - The token is sent in an `Authorization` header and nowhere else: not in the address, not
//!   in a log, not in an error. `Debug` and `Display` of a [`Token`] write `<redacted>`.
//! - An address with a user name, a password, a query or a fragment is refused, and so is `http` for any
//!   host that is not this machine ([`UrlError`]).
//! - A body that is received is untrusted: it is the bytes somebody stored, checked against the
//!   id that was asked for, and never interpreted.

mod failure;
mod http;
mod input;
mod media;
mod reply;
mod retrieve;
mod server_url;
mod token;
mod upload;

pub use failure::{ConflictKind, DecodeError, Failure, TransportError};
pub use http::Client;
pub use input::{InputError, level};
pub use media::{Body, classify, is_text_media};
pub use reply::{Headers, named_document, next_start, reply, reply_bytes};
pub use retrieve::{Document, Limit, Retrieved};
pub use server_url::{ServerUrl, UrlError};
pub use token::{Token, TokenError};
pub use upload::{Meta, Upload, UploadError};
