//! The JSON shapes of what crosses a network boundary, and the one mapping each way
//! between them and the types of [`crate::domain`] and [`crate::app`].
//!
//! The server (`docnook-server`) writes these shapes and a client of its HTTP
//! surface reads them, so the mapping is in the core, where both can use it, and
//! behind the feature `api`, so that a library user does not build serde. The
//! domain keeps no serde form (see its module doc); this module is where a value
//! gets one, and the only place.
//!
//! ```text
//! domain / app value ──from_domain──> shape (dto) ──serde_json──> JSON text
//! domain value <──────parse────────── shape (dto) <─serde_json─── JSON text
//! ```
//!
//! - [`dto`]: the shapes. They carry no rule.
//! - [`from_domain`]: a domain or app value to its shape. Total: every variant of
//!   every sum is listed, so a variant added to the domain stops this module
//!   compiling until its shape is decided.
//! - [`parse`]: a shape to the domain value it stands for, for the shapes a
//!   client sends (a link, a verify request) and for the parts of a record that
//!   a value can be rebuilt from (an entry, an origin, an addition, the entries
//!   of an unknown kind). It checks through the constructor of the value, so what
//!   comes out meets its rules. A record itself is not rebuilt from its shape,
//!   because it is the fold of entries and only
//!   [`Record::fold`](crate::domain::Record::fold) makes one (rule 3 of
//!   `docnook::model`).
//!
//! # What a shape keeps
//!
//! - **A sum stays a sum.** An enum of the domain is an enum of the shape tagged
//!   by `"kind"`, never an `Option` or a `bool` made from it, so a client can tell
//!   `removed` from `set_aside` and `missing` from `corrupt`.
//! - **A partial record says so, and passes the rest on.** The entries of a kind
//!   this version does not know (`unknown`: the kind name and the payload) and
//!   the stored items that could not be read (`unreadable`: the bytes exactly as
//!   stored, in base64, with the family of the reason) are in the shape as they
//!   were stored, next to `completeness` (rule 9 of `docnook::model`). The
//!   reason of an unreadable item is its family only (`undecodable`, `id`,
//!   `value`, `entry`): the rules it broke are a matter of the stored text, which
//!   `raw` keeps whole. A list of summaries says the same of each record it shows:
//!   `completeness`, `unknown` and `unreadable` are those of the record, and
//!   [`parse::completeness`] gives back the judgement the domain made.
//! - **No place and no credential.** A failure of a place is its kind
//!   (`unavailable`, `denied`, `other`) and nothing of what the place said.
//! - **Bytes that are not text are base64**, the standard alphabet with padding.
//! - **The names a server writes and a client reads are defined once.** The `code` of
//!   an error is the name of an [`ErrorCodeDto`], the `kind` of an origin is the name of
//!   an [`OriginKindDto`], and a report carries the [`VerdictDto`] that
//!   [`Report::verdict`](crate::app::Report::verdict) decided, so a client reads these
//!   and does not make the decision again. `ErrorDto::code` stays text, so that a code
//!   of a later version is read as text and told as one that is not known. The names of
//!   the parameters of a query string (an add, a remove, an unlink, a list of summaries) are written in
//!   [`query`], by the shape the client makes the query from and the server reads it into.
//!
//! # Errors
//!
//! [`parse::ParseError`] says which rule a shape broke, by the error of the domain
//! type that refused it. Fix the text in the shape as that type's doc gives it.

pub mod dto;
pub mod from_domain;
pub mod parse;
pub mod query;

pub use dto::*;
pub use parse::ParseError;
pub use query::{AddQueryDto, QueryFault, RemoveQueryDto, SummariesQueryDto, UnlinkQueryDto};

#[cfg(test)]
mod tests;
