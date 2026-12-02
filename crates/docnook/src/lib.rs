//! A thin hosted store for reference material: any file, kept unchanged and addressed by SHA-256, for coding agents over MCP
//!
//! The umbrella crate: the one name users depend on, and the
//! `docnook` command (`src/main.rs`, behind the default `cli`
//! feature). The code lives in `docnook-core`; this crate re-exports
//! it. A library user writes `default-features = false` to leave out what only
//! the command needs. Its doc is the front page of the project's
//! documentation. The words and the rules of the model are in [`model`], and
//! the design is written in the docs of the crates and modules: a change in
//! behaviour changes the text that states it in the same commit.
//!
//! # Why it exists
//!
//! An agent that works from primary sources needs the sources themselves, kept
//! as they were: a specification, a paper, a screenshot, a scanned page, a
//! data file someone published, a web page that may be gone next year. Any
//! file can be such material. What makes it a document here is its role, not
//! its format: it is kept for reference and never edited.
//!
//! Notes about a source are rewritten many times; the source is not. Keeping
//! both in one store bends both: every mechanism that suits something being
//! rewritten (versions, history, appending) is meaningless or costly for a
//! file that never changes, and a store built for unchanging bytes has no use
//! for any of them. The line is between what is rewritten and what is kept,
//! not between text and binary: a text file kept as a source is a document
//! too.
//!
//! Left as files in a directory, or as a bucket and a set of credentials
//! configured on each machine, sources scatter and go stale without anyone
//! noticing: nothing says whether a file was really stored, whether the copy
//! made as a backup still matches, or whether a restore would work. docnook
//! is the minimum that answers those questions: one service every project
//! reaches through one registration, which keeps each document under the hash
//! of its bytes, proves a write by reading it back, and can check on demand
//! that everything it holds is still there and still intact.
//!
//! It is deliberately small. It holds originals and the least that must be
//! known about where each came from. Titles, summaries, excerpts and
//! classification belong in notes, kept elsewhere, which point at a document
//! by its hash.
//!
//! # The model
//!
//! The words docnook uses (document, reference, record, entry, origin and the
//! rest) and the rules of the model, with the one decided exception about the
//! natural key, are stated in [`model`] and nowhere else.
//!
//! # Storing and proving
//!
//! The bytes are delegated to S3-compatible object storage; docnook does not
//! reimplement it. What docnook adds is the proof.
//!
//! ```text
//! add
//!   client   hash the file, send sha256 + size + bytes
//!   server   hash the bytes            -> mismatch: refuse, keep nothing
//!            for each location:
//!              already there and intact -> skip the write
//!              write in one request
//!              read back, hash again    -> mismatch: fail, say which location
//!            answer success only after every location verified
//!
//! verify
//!   wanted   the references a caller holds (for example, every reference
//!            found in its notes)
//!   stored   what each location lists
//!   level    exists | content (read everything, hash it) | sample
//!   answer   per location, a line for each document it lists: healthy,
//!            missing, corrupt, a size that differs, bytes the record does not
//!            say are stored, or not checked; and the level run
//!   set aside  when asked, the bytes a read proved corrupt are moved out of
//!            the name's way (rule 12 of `model`), never deleted
//! ```
//!
//! - A write is acknowledged only when it is durable. There is no background
//!   queue between accepting a document and storing it.
//! - What is accepted, when a write counts as done, and that bytes already in a
//!   location are not replaced, are rule 11 of [`model`].
//! - A storage provider's own checksum handling is not relied on. Whether a
//!   provider rejects a wrong checksum differs from one to the next and is
//!   not always documented, so the read-back is what counts.
//! - An upload is a single request. A multipart upload's SHA-256 is a hash of
//!   part hashes, not of the document, and could not be compared with the
//!   identity.
//! - "It is listed" and "its bytes still hash to its name" are different
//!   facts. Verify says which of the two it established.
//! - A corrupt object is set aside, not deleted (rule 12 of [`model`]). It is
//!   repaired only from a copy in another location that hashes correctly.
//! - Deleting is a separate permission. A credential without it cannot remove
//!   a document, and a removal leaves an entry saying so.
//! - Whether the service is running and whether the documents are intact are
//!   different questions. A health endpoint answers the first; only a verify
//!   that ran and reported answers the second.
//!
//! # Map
//!
//! - The words and the rules of the model: [`model`].
//! - The types of the model: [`domain`].
//! - The use cases (add, get, record, list, link, unlink, remove, verify) and the ports
//!   they need (`Location`, `Clock`, `Digester`): [`app`].
//! - The adapters behind those ports: [`infra`] for the ones that need nothing
//!   from outside, and the crate `docnook-store` for the places that are
//!   object stores (Amazon S3, Backblaze B2, Google Cloud Storage), with the
//!   stored form they share.
//! - The JSON shapes of what crosses a network boundary, and the one mapping
//!   between them and the types above: the module `api` of `docnook-core`,
//!   behind its feature `api` (so it is not in this crate's documentation unless
//!   the feature is on).
//! - The service that is hosted for others: the crate `docnook-server`, whose
//!   crate doc holds its configuration, the token table, the HTTP surface and
//!   the status of each answer.
//!
//! # Layers
//!
//! ```text
//! docnook (lib, and the command with `cli`) ──> docnook-core
//! docnook-store (the places: S3, B2, GCS) ────> docnook-core
//! docnook-server (HTTP, tokens, memory) ──────> docnook-core (feature `api`), docnook-store
//!
//! docnook-core:   infra ──> app ──> domain
//!                 api   ──> app ──> domain      (feature `api`; api and infra do not use each other)
//! docnook-server: http ──> tokens ──> places ──> budget      status: the one mapping to HTTP
//! ```
//!
//! `domain` is pure: it never touches storage, the network or the clock.
//! `app` reaches the outside world only through its ports. `infra` implements
//! them. `api` gives the values of the domain and of the use cases the shape they
//! have in JSON, and the domain and `app` know no serde. `docnook-store`
//! implements the same port for the object stores and keeps the cloud SDK and its
//! HTTP stack out of the core; this crate does not re-export it. The service that
//! is hosted for others is a package of its own, `docnook-server`; the command a
//! user runs locally, including the MCP server that speaks over standard input
//! and output and moves files between the local disk and the hosted service, is
//! this package's binary.
//!
//! # Security
//!
//! - Every call carries a bearer token. The token decides the space, the
//!   actor name written into entries, and whether deleting is allowed. There
//!   are two levels of permission: a token reads and writes, and a token that
//!   may delete also removes and sets aside; a token that may not is refused
//!   where deleting is asked, and no use case runs for it. The service keeps
//!   only a digest of each token.
//! - Storage credentials exist only in the hosted service's configuration.
//!   A client holds a URL and a token, nothing else.
//! - A file is named relative to a root directory the operator configures;
//!   a name that resolves outside it is refused.
//! - Document bytes are untrusted input. They are hashed and stored, never
//!   interpreted.
//! - Stored bytes are not encrypted by docnook.
//!
//! # Compatibility
//!
//! Entries are kept for good, so what a version reads of them is a promise
//! that later versions have to keep in mind.
//!
//! - When a version knows more kinds of entry, the same set of entries can give
//!   a different record: an entry that was unknown takes its place in the order
//!   by its kind, which can differ from its place before. The order is in
//!   [`domain`].
//! - A version can add a variant to `EntryKind` and to `Content` (the kind
//!   `set_aside` and the state `SetAside` came this way), so a `match` on
//!   either that lists every variant stops compiling. An earlier version
//!   carries an entry of kind `set_aside` as an unknown entry, and a store
//!   written by a later version stays readable by it, as a partial record.
//! - Two unknown entries, or two unreadable items, are the same when their
//!   stored bytes are the same. The same fact written in two encodings counts
//!   twice.
//! - The rules of a value (the characters it may hold, its upper limit) can
//!   change. Narrowing one makes an existing entry unreadable to the later
//!   version; widening one makes an entry written by the later version
//!   unreadable to the earlier.
//!
//! # Limitations
//!
//! Entries are appended with no coordination between writers, and these limits
//! follow from that.
//!
//! By rule 10 of [`model`], an entry of a writer sorts after every entry that
//! writer read. What remains is between writers that wrote without reading each
//! other's entries, which includes two processes that use the same actor name:
//!
//! - Time is the clock of the writer. When one writer's clock is behind
//!   another's, the entry it writes later can sort before the other's earlier
//!   one.
//! - Entries that one actor wrote in the same millisecond and that are equal in
//!   every part count as one.
//! - When two writers do opposite things in the same millisecond (add and
//!   remove a link, add and remove the bytes, add and set aside), which one
//!   wins is decided by the order of entries rather than by which was written
//!   first: for two writers, by their actor names; for one writer, by the kind
//!   of entry. See [`domain`].
//!
//! Others follow from appending without coordination and from not deleting a
//! corrupt object:
//!
//! - When a remove and an add of the same bytes overlap, the record can say a
//!   document is stored while its bytes are gone: the add found the bytes
//!   intact and recorded itself, and the remove then deleted them. A read of the
//!   document answers that the bytes are missing, a verify finds it as missing,
//!   and adding the same bytes again restores it.
//! - A document whose stored bytes are corrupt is refused by both add and
//!   remove, because a corrupt object is neither replaced nor deleted, until a
//!   verify sets it aside (rule 12 of [`model`]); then add and remove go on as
//!   they do for a document that is not stored.
//! - A verify judges a document against its record read before and after it
//!   looked at the bytes, and looks once more when the two differ. A document
//!   that changes after that can still be reported as missing, or as bytes the
//!   record does not say are stored (an add in progress looks like this too);
//!   one that keeps changing is not checked. A verify only reports these and
//!   moves nothing for them.
//! - When a verify has moved bytes and the entry that says so is not written
//!   (the write failed or the process stopped), or the location failed while
//!   it moved them, the bytes are kept under their name or under the set-aside
//!   name, or under both, and no entry says so. The next verify reports the
//!   document as corrupt (under both, a verify that sets aside finishes the
//!   move), missing or not stored, or, when no entry names it, does not list it at all; nothing is
//!   lost, and adding the right bytes brings the document back.
//! - An entry whose write stopped midway can leave a half-written item. It is
//!   read as an unreadable item (the mapper contract in [`domain`]), and the
//!   record of that document stays partial (rule 9 of [`model`]): nothing
//!   repairs or removes the item, and nothing else about the document is
//!   lost.
//!
//! The places differ in what they can promise, and an adapter is given the
//! `Location` trait only under conditions it states in its own doc (the crate
//! `docnook-store`, whose crate doc holds the details):
//!
//! - A bucket of Backblaze B2 has no conditional write, so its adapter orders
//!   the writes of one process with locks and needs that process to be the only
//!   one that writes under its prefix. Two writers can both be told they stored
//!   the same bytes, or both took the same bytes off a name. B2 documents no
//!   read-after-write guarantee either, so a reader in another process may not
//!   see a write that has returned.
//! - A bucket of S3 or of B2 takes one request for an upload, which holds at
//!   most 5 GiB; larger bytes are refused and nothing is written.
//! - A bucket that keeps earlier versions of what is deleted is refused for S3
//!   and for Google Cloud Storage, since a deleted object would still be
//!   readable and a removal would not hold; so is a Google Cloud Storage bucket
//!   that keeps what is deleted for a while (soft delete, which a new bucket has
//!   for seven days until its retention is set to 0).
//!
//! # What is deliberately absent
//!
//! Titles, tags, categories, summaries, free-form key-value metadata, typed
//! links, full-text or semantic search, text extraction, and any rewriting of
//! a stored document. A field that someone has to judge and fill in is left
//! out; what the record holds is what a machine knows at the moment a
//! document arrives. Free-form fields are left out because they become the
//! place where missing fields are encoded in prose, which then has to be
//! parsed and migrated. When something is missing, the answer is a new kind
//! of entry with a defined shape, or a note in the store that holds notes.
//!
//! Extracting text is done by whatever tool the caller has, and the result is
//! registered as a derived document.
#![warn(missing_docs)]

pub mod model;

pub use docnook_core::*;
