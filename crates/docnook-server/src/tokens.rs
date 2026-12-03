//! Who a request is: the one place that turns a bearer token into a space, an actor
//! and a permission to delete.
//!
//! ```text
//! token table (a TOML file)          places (one SpaceLibrary per space it names)
//!      │  TokenTable::parse                 │
//!      └───────────────┬────────────────────┘
//!                      ▼ Tokens::build     a table entry with no place is a failure to start
//!                   Tokens
//!                      │ Tokens::grant(Authorization header)
//!                      ▼
//!            Result<Grant, Refused>        Grant: the space's library, the actor, the permission
//!                      │
//!      Grant::add, get, record, list, summaries, link, unlink, verify   use cases that never delete
//!      Grant::may_delete ──> Result<DeleteGrant, Forbidden>
//!      DeleteGrant::remove, verify_set_aside                        the use cases that delete
//! ```
//!
//! What a token stands for is decided here and nowhere else: which space's
//! [`SpaceLibrary`], which actor name is written into the entries, and whether
//! deleting is allowed ([`DeletePermission`]). A handler is given a [`Grant`] and can
//! do only what its methods do:
//!
//! - **The library is closed in the grant.** The fields of [`Grant`] and
//!   [`SpaceLibrary`] are private and nothing gives the [`Library`](docnook_core::app::Library) out, so there is
//!   no way to call a use case of another space, or with another actor.
//! - **Deleting is asked for.** A use case that deletes (a removal, and a verify that
//!   sets bytes aside) is a method of [`DeleteGrant`] only, and the only way to a
//!   [`DeleteGrant`] is [`Grant::may_delete`]. Without the permission it answers
//!   [`Forbidden`] and no use case is called; with it, the handler cannot forget the
//!   check, because there is nothing to call before it.
//!
//! ```compile_fail,E0599
//! use docnook_core::domain::{DocumentId, Reason};
//! use docnook_server::tokens::Grant;
//!
//! async fn remove_without_asking(grant: &Grant, id: &DocumentId, reason: Reason) {
//!     let _removed = grant.remove(id, reason).await;
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use docnook_core::domain::Level;
//! use docnook_server::tokens::Grant;
//!
//! async fn set_aside_without_asking(grant: &Grant) {
//!     let _report = grant.verify_set_aside(Level::Content).await;
//! }
//! ```
//!
//! ```compile_fail,E0451
//! use docnook_server::tokens::{DeleteGrant, Grant};
//!
//! fn forge(grant: &Grant) -> DeleteGrant<'_> {
//!     DeleteGrant { grant }
//! }
//! ```
//!
//! # The token table
//!
//! A token is 32 random bytes in base64url without padding. The table keeps the
//! SHA-256 of each, never the token (see the crate doc for how to issue one). A bare
//! SHA-256 is enough because the token is random and long: there is nothing to guess
//! and a salt would only protect a password.
//!
//! ```toml
//! [[token]]
//! digest = "sha256:<64 lowercase hex digits>"
//! space  = "team-a"        # a-z, 0-9 and `-`, 1 to 63 characters
//! actor  = "alice"         # written into the entries this token causes
//! delete = "denied"        # "allowed" or "denied"
//! ```
//!
//! A table that cannot be read is a failure to start ([`TokensError`]); it is read
//! once, so a change to it takes a restart.
//!
//! # Checking a token
//!
//! The digest of the token that came is compared with every entry of the table, with
//! [`subtle::ConstantTimeEq`], and the loop does not stop at the first match, so how
//! long the check takes does not say which entry, or how many, matched. What was
//! wrong with a refused request is told to the log only ([`Refused`]); the client
//! is told only that it is not authenticated.
//!
//! # Errors
//!
//! [`TokensError`] names the entry by its position in the table (`token #2`) and
//! never prints a digest or a token. [`Refused`] is a request that is not
//! authenticated (401); [`Forbidden`] is one that is, and may not delete (403).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use docnook_core::app::{
    AddError, Added, Fetched, GetError, LinkError, LocationError, Page, PageSize, RemoveError,
    Removed, Report, SetAside, Start, Upload, VerifyError,
};
use docnook_core::domain::{
    Actor, DocumentId, FileName, Level, MediaType, Origin, Reason, Record, Uri, ValueError,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::places::{Space, SpaceError, SpaceLibrary};

/// Whether a token may delete: remove a document, and set aside corrupt bytes.
///
/// It is not a `bool` and it is not the domain's `Removal` (the record of a removal
/// that happened); it is a permission that a token has or does not have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletePermission {
    /// The token may delete.
    Allowed,
    /// The token may not delete.
    Denied,
}

/// A word that is not the name of a [`DeletePermission`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("not the name of a permission to delete")]
pub struct UnknownPermission;

impl DeletePermission {
    /// Every permission, in the order a table is told them.
    pub const ALL: [Self; 2] = [Self::Allowed, Self::Denied];

    /// The word the token table has for it: the one place each is written.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::Denied => "denied",
        }
    }

    /// The words of every permission, for a sentence that tells which are allowed.
    #[must_use]
    pub fn choices() -> String {
        Self::ALL
            .iter()
            .map(|permission| format!("\"{}\"", permission.name()))
            .collect::<Vec<_>>()
            .join(" or ")
    }
}

impl std::str::FromStr for DeletePermission {
    type Err = UnknownPermission;

    fn from_str(text: &str) -> Result<Self, UnknownPermission> {
        Self::ALL
            .into_iter()
            .find(|permission| permission.name() == text)
            .ok_or(UnknownPermission)
    }
}

/// A request that is not authenticated. Which of these it was goes to the log and
/// not to the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum Refused {
    /// There is no `Authorization` header.
    #[error("there is no Authorization header")]
    Missing,
    /// The header is not `Bearer <token>`, or the token holds characters a token
    /// does not.
    #[error("the Authorization header is not a bearer token")]
    Malformed,
    /// The token is not in the table.
    #[error("the token is not in the table")]
    Unknown,
}

/// The token may not delete.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("{}", Forbidden::MESSAGE)]
pub struct Forbidden;

impl Forbidden {
    /// What a client is told: the one sentence of it.
    pub const MESSAGE: &'static str = "this token may not delete";
}

/// The most bytes a token may have.
const TOKEN_MAX: usize = 512;

/// The token in a header `Bearer <token>`.
fn bearer(header: &[u8]) -> Result<&[u8], Refused> {
    let split = header
        .iter()
        .position(|&byte| byte == b' ')
        .ok_or(Refused::Malformed)?;
    let (scheme, rest) = header.split_at(split);
    if !scheme.eq_ignore_ascii_case(b"bearer") {
        return Err(Refused::Malformed);
    }
    let token = rest.trim_ascii_start();
    // The characters of a `token68`: what base64, base64url and hex tokens are made of.
    let in_alphabet = |byte: &u8| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(byte);
    if token.is_empty() || token.len() > TOKEN_MAX || !token.iter().all(in_alphabet) {
        return Err(Refused::Malformed);
    }
    Ok(token)
}

/// `sha256:` and the 64 lowercase hex digits of the SHA-256 of `token`: what the
/// token table keeps of a token.
#[must_use]
pub fn digest_of(token: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(token)))
}

/// Why the token table cannot be used. An entry is named by its position, counting
/// from 1, and no digest or token is ever printed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum TokensError {
    /// The text is not TOML of the shape of the table.
    #[error("the token table is not valid, near line {line}: {message}")]
    Shape {
        /// The line the error is near, counting from 1.
        line: usize,
        /// What kind of error, without the text it was found in.
        message: String,
    },
    /// A digest is not `sha256:` and 64 hex digits.
    #[error("token #{index}: the digest is not `sha256:` and 64 hex digits")]
    Digest {
        /// The position of the entry.
        index: usize,
    },
    /// Two entries have the same digest.
    #[error("token #{second}: the digest is the same as that of token #{first}")]
    DuplicateDigest {
        /// The position of the first entry with it.
        first: usize,
        /// The position of the second.
        second: usize,
    },
    /// A space name is not a [`Space`].
    #[error("token #{index}: the space is not valid: {why}")]
    Space {
        /// The position of the entry.
        index: usize,
        /// Which rule failed.
        why: SpaceError,
    },
    /// An actor name is not an [`Actor`].
    #[error("token #{index}: the actor is not valid: {why}")]
    Actor {
        /// The position of the entry.
        index: usize,
        /// Which rule failed.
        why: ValueError,
    },
    /// `delete` is not the name of a [`DeletePermission`] (`"allowed"` or `"denied"`).
    #[error("token #{index}: `delete` is not {}", DeletePermission::choices())]
    Delete {
        /// The position of the entry.
        index: usize,
    },
    /// An entry names a space that has no place.
    #[error("token #{index}: the space `{space}` has no place")]
    NoPlace {
        /// The position of the entry.
        index: usize,
        /// The space.
        space: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    #[serde(default)]
    token: Vec<RawToken>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawToken {
    digest: String,
    space: String,
    actor: String,
    delete: String,
}

#[derive(Debug)]
struct TableEntry {
    digest: [u8; 32],
    space: Space,
    actor: Actor,
    delete: DeletePermission,
}

/// The token table, read and checked, before any place is built from it.
#[derive(Debug)]
pub struct TokenTable {
    entries: Vec<TableEntry>,
}

impl TokenTable {
    /// Reads the table from the text of the file.
    ///
    /// # Errors
    ///
    /// [`TokensError`] for a text that is not the table, a digest that is not a
    /// digest, two entries with one digest, a space or an actor that breaks its
    /// rules, and a `delete` that is not `allowed` or `denied`.
    pub fn parse(text: &str) -> Result<Self, TokensError> {
        let raw: RawTable = toml::from_str(text).map_err(|error| TokensError::Shape {
            line: error.span().map_or(1, |span| {
                text[..span.start.min(text.len())].matches('\n').count() + 1
            }),
            message: error
                .message()
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
        })?;
        let mut entries: Vec<TableEntry> = Vec::with_capacity(raw.token.len());
        for (position, token) in raw.token.iter().enumerate() {
            let index = position + 1;
            let digest = parse_digest(&token.digest).ok_or(TokensError::Digest { index })?;
            if let Some(first) = entries.iter().position(|entry| entry.digest == digest) {
                return Err(TokensError::DuplicateDigest {
                    first: first + 1,
                    second: index,
                });
            }
            entries.push(TableEntry {
                digest,
                space: Space::new(&token.space).map_err(|why| TokensError::Space { index, why })?,
                actor: Actor::new(&token.actor).map_err(|why| TokensError::Actor { index, why })?,
                delete: token
                    .delete
                    .parse::<DeletePermission>()
                    .map_err(|_| TokensError::Delete { index })?,
            });
        }
        Ok(Self { entries })
    }

    /// The spaces the table names, each once: the places to build.
    #[must_use]
    pub fn spaces(&self) -> BTreeSet<Space> {
        self.entries
            .iter()
            .map(|entry| entry.space.clone())
            .collect()
    }
}

/// The 32 bytes of a digest written `sha256:` and 64 hex digits.
fn parse_digest(text: &str) -> Option<[u8; 32]> {
    let digits = text.strip_prefix("sha256:")?;
    let mut digest = [0_u8; 32];
    hex::decode_to_slice(digits, &mut digest).ok()?;
    Some(digest)
}

#[derive(Debug)]
struct Entry {
    digest: [u8; 32],
    grant: Grant,
}

/// What a table of tokens stands for: the token to a [`Grant`].
#[derive(Debug)]
pub struct Tokens {
    entries: Vec<Entry>,
}

impl Tokens {
    /// Joins the table to the places of the spaces it names. The places are built
    /// after the table is read (see [`TokenTable::spaces`]), so that a space with no
    /// place cannot be reached at run time: it is a failure to start.
    ///
    /// # Errors
    ///
    /// [`TokensError::NoPlace`] for an entry whose space has no library in `places`.
    pub fn build(
        table: TokenTable,
        places: impl IntoIterator<Item = SpaceLibrary>,
    ) -> Result<Self, TokensError> {
        let places: BTreeMap<Space, Arc<SpaceLibrary>> = places
            .into_iter()
            .map(|place| (place.space().clone(), Arc::new(place)))
            .collect();
        let mut entries = Vec::with_capacity(table.entries.len());
        for (position, entry) in table.entries.into_iter().enumerate() {
            let library =
                places
                    .get(&entry.space)
                    .cloned()
                    .ok_or_else(|| TokensError::NoPlace {
                        index: position + 1,
                        space: entry.space.as_str().to_owned(),
                    })?;
            entries.push(Entry {
                digest: entry.digest,
                grant: Grant {
                    library,
                    actor: entry.actor,
                    delete: entry.delete,
                },
            });
        }
        Ok(Self { entries })
    }

    /// What the `Authorization` header stands for.
    ///
    /// # Errors
    ///
    /// [`Refused`] when there is no header, when it is not a bearer token, or when
    /// the token is not in the table.
    pub fn grant(&self, authorization: Option<&[u8]>) -> Result<Grant, Refused> {
        let header = authorization.ok_or(Refused::Missing)?;
        let token = bearer(header)?;
        let digest = Sha256::digest(token);
        let mut found: Option<&Entry> = None;
        for entry in &self.entries {
            if bool::from(entry.digest[..].ct_eq(&digest[..])) {
                found = Some(entry);
            }
        }
        found
            .map(|entry| entry.grant.clone())
            .ok_or(Refused::Unknown)
    }
}

/// What one token may do: the use cases of one space, as one actor, and delete or
/// not. Made only by [`Tokens::grant`].
///
/// The use cases that never delete are methods of the grant. The ones that delete
/// are methods of [`DeleteGrant`], which [`Grant::may_delete`] gives only to a token
/// with the permission.
#[derive(Clone, Debug)]
pub struct Grant {
    library: Arc<SpaceLibrary>,
    actor: Actor,
    delete: DeletePermission,
}

impl Grant {
    /// The name of the space the token reaches.
    #[must_use]
    pub fn space(&self) -> &Space {
        self.library.space()
    }

    /// Whether the token may delete.
    #[must_use]
    pub fn delete_permission(&self) -> DeletePermission {
        self.delete
    }

    /// The one check of the permission to delete.
    ///
    /// # Errors
    ///
    /// [`Forbidden`] when the token may not delete.
    pub fn may_delete(&self) -> Result<DeleteGrant<'_>, Forbidden> {
        match self.delete {
            DeletePermission::Allowed => Ok(DeleteGrant { grant: self }),
            DeletePermission::Denied => Err(Forbidden),
        }
    }

    /// `Library::add`, as the token's actor.
    ///
    /// # Errors
    ///
    /// See [`AddError`].
    pub async fn add(
        &self,
        upload: Upload,
        media_type: MediaType,
        file_name: Option<FileName>,
        origin: Origin,
    ) -> Result<Added, AddError> {
        self.library
            .library()
            .add(upload, media_type, file_name, origin, self.actor.clone())
            .await
    }

    /// `Library::get`.
    ///
    /// # Errors
    ///
    /// See [`GetError`].
    pub async fn get(&self, id: &DocumentId) -> Result<Fetched, GetError> {
        self.library.library().get(id).await
    }

    /// `Library::record`.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the entries cannot be read.
    pub async fn record(&self, id: &DocumentId) -> Result<Record, LocationError> {
        self.library.library().record(id).await
    }

    /// `Library::list`.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the place cannot list.
    pub async fn list(&self) -> Result<Vec<DocumentId>, LocationError> {
        self.library.library().list().await
    }

    /// `Library::summaries`: one page of the records of the space's documents.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the place cannot list or the record of a document of the
    /// page cannot be read.
    pub async fn summaries(&self, start: &Start, size: PageSize) -> Result<Page, LocationError> {
        self.library.library().summaries(start, size).await
    }

    /// `Library::link`, as the token's actor.
    ///
    /// # Errors
    ///
    /// See [`LinkError`].
    pub async fn link(&self, id: &DocumentId, uri: Uri) -> Result<Record, LinkError> {
        self.library
            .library()
            .link(id, uri, self.actor.clone())
            .await
    }

    /// `Library::unlink`, as the token's actor.
    ///
    /// # Errors
    ///
    /// See [`LinkError`].
    pub async fn unlink(&self, id: &DocumentId, uri: Uri) -> Result<Record, LinkError> {
        self.library
            .library()
            .unlink(id, uri, self.actor.clone())
            .await
    }

    /// `Library::verify` that sets nothing aside.
    ///
    /// # Errors
    ///
    /// See [`VerifyError`].
    pub async fn verify(&self, level: Level) -> Result<Report, VerifyError> {
        self.library.library().verify(level, SetAside::No).await
    }
}

/// The use cases that delete, for a token that may. Made only by
/// [`Grant::may_delete`].
#[derive(Debug)]
pub struct DeleteGrant<'a> {
    grant: &'a Grant,
}

impl DeleteGrant<'_> {
    /// `Library::remove`, as the token's actor.
    ///
    /// # Errors
    ///
    /// See [`RemoveError`].
    pub async fn remove(&self, id: &DocumentId, reason: Reason) -> Result<Removed, RemoveError> {
        self.grant
            .library
            .library()
            .remove(id, reason, self.grant.actor.clone())
            .await
    }

    /// `Library::verify` that sets aside the bytes a read proves corrupt, under the
    /// token's actor.
    ///
    /// # Errors
    ///
    /// See [`VerifyError`].
    pub async fn verify_set_aside(&self, level: Level) -> Result<Report, VerifyError> {
        self.grant
            .library
            .library()
            .verify(level, SetAside::Yes(self.grant.actor.clone()))
            .await
    }
}
