//! A thin hosted store for reference material: any file, kept unchanged and addressed by SHA-256, for coding agents over MCP
//!
//! The umbrella crate: the one name users depend on, and the
//! `docnook` command (`src/main.rs`, behind the default `cli`
//! feature). The code lives in `docnook-core`; this crate re-exports
//! it. A library user writes `default-features = false` to leave out what only
//! the command needs. Its doc is the front page of the project's
//! documentation, and the design document: a change in behaviour changes this
//! text in the same commit.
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
//! # Glossary
//!
//! - **Document**: a sequence of bytes kept unchanged. Its identity is the
//!   SHA-256 of those bytes, written `sha256:<64 hex digits>`. Any file is
//!   one: a PDF, an image, a plain-text or Markdown file, a saved web page,
//!   a dataset, an archive. The word names what the file is kept for, not a
//!   kind of file. The digits are lowercase hex only.
//! - **Reference**: how anything outside names a document:
//!   `doc:sha256:<64 hex digits>`. The text of a document has these two forms
//!   and no other; text in one form is refused as the other.
//! - **Record**: what is known about a document besides its bytes. It is the
//!   result of reading that document's entries in order. The links it shows
//!   are the set that adding and removing in that order leaves, and facts
//!   that disagree (two adds that state different sizes, an entry about
//!   another document) appear in it as conflicts rather than being dropped.
//! - **Entry**: one immutable, timestamped statement about a document. Nothing
//!   is ever edited; a change is a new entry.
//! - **Origin**: where a document came from. One of: fetched (a URL and the
//!   date of retrieval), derived (the document it was made from, and the tool
//!   and version that made it), or added by hand (neither).
//! - **Derived document**: a document made from another by a tool, such as
//!   the text read out of a PDF. It is a document of its own, with its own
//!   hash, whose origin names its source.
//! - **Link**: a URI attached to a document as related material. Untyped.
//! - **Location**: one place the bytes and entries are stored, such as a
//!   bucket at one provider.
//! - **Space**: a closed set of documents. Which space a call reaches is
//!   decided by the credential, never by an argument.
//! - **Verify**: checking what is stored against what should be stored, per
//!   location.
//!
//! # The model
//!
//! ```text
//! Document   sha256 -> bytes                              never changes
//! Entry      (sha256, time, actor, kind, payload)         never changes
//!   added      size, media type, original file name
//!   origin     fetched(url, retrieved_at)
//!              | derived(from: sha256, tool, version)
//!              | by hand
//!   link       add(uri) | remove(uri)
//!   removed    the bytes were deleted, and why
//! Record     fold of a document's entries, in order
//! ```
//!
//! Rules, each with one owner:
//!
//! 1. A document is its bytes. Adding the same bytes twice names the same
//!    document; the second add stores nothing new and records another origin.
//! 2. Bytes are never modified in place and nothing is written into them.
//!    Whatever is learned about a document goes into entries, outside the
//!    bytes, so the hash keeps meaning what it meant.
//! 3. The record is not stored. It is computed from the entries, so there is
//!    no object that two writers could replace at the same time. The order of
//!    the entries is decided by a total order on the entries themselves, not
//!    by the order in which they are read; it is defined in [`domain`].
//! 4. A document can have several origins: the same file fetched from two
//!    URLs is one document with two origin entries. The first is the one
//!    shown when one is asked for.
//! 5. A fetched origin's URL is never rewritten, including after the URL
//!    stops answering. The stored bytes are the archived copy and the
//!    retrieval date is its date.
//! 6. Text obtained from a document is a derived document, not a field of the
//!    original. Running a better tool later adds another derived document
//!    beside the first; neither replaces the other.
//! 7. A relation is stored on one side only: the side that points. A derived
//!    document names its source; a note names the document it is about. The
//!    reverse direction (what was derived from this, what cites this) is
//!    computed, never stored, so the two sides cannot disagree.
//! 8. Entries live in the same location as the bytes they describe. Any index
//!    (listings, reverse lookups) is rebuilt from the location and can be
//!    thrown away; nothing exists only in an index.
//! 9. An entry of a kind this version does not know is kept and passed on,
//!    not dropped. A stored item that cannot be read at all is kept too: it
//!    appears in the record with its bytes as stored. A record that has
//!    either is partial, and says so; what that means for each of its parts
//!    is written in [`domain`].
//!
//! A decided exception: a document keeps a natural key. A document has no
//! surrogate key, no number or random id that stands for it; the SHA-256 of
//! its bytes is its identity. Its bytes never change, and a second key for
//! the same bytes would make one file two documents, which rule 1 forbids. The
//! one thing that changes over time is the record, and the record is not
//! stored (rule 3), so nothing that is stored needs a key apart from its
//! content.
//!
//! # Storing and proving
//!
//! The bytes are delegated to S3-compatible object storage; docnook does not
//! reimplement it. What docnook adds is the proof.
//!
//! ```text
//! add
//!   client   hash the file, send sha256 + size + bytes
//!   server   hash while receiving      -> mismatch: refuse, keep nothing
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
//!   answer   per location: missing, corrupt, orphaned, and the level run
//! ```
//!
//! - A write is acknowledged only when it is durable. There is no background
//!   queue between accepting a document and storing it.
//! - A storage provider's own checksum handling is not relied on. Whether a
//!   provider rejects a wrong checksum differs from one to the next and is
//!   not always documented, so the read-back is what counts.
//! - An upload is a single request. A multipart upload's SHA-256 is a hash of
//!   part hashes, not of the document, and could not be compared with the
//!   identity.
//! - "It is listed" and "its bytes still hash to its name" are different
//!   facts. Verify says which of the two it established.
//! - A corrupt object is set aside, not deleted. It is repaired only from a
//!   copy in another location that hashes correctly.
//! - Deleting is a separate permission. A credential without it cannot remove
//!   a document, and a removal leaves an entry saying so.
//! - Whether the service is running and whether the documents are intact are
//!   different questions. A health endpoint answers the first; only a verify
//!   that ran and reported answers the second.
//!
//! # Map
//!
//! - The rules and types of the model: [`domain`].
//! - The use cases (add, get, list, link, remove, verify) and the ports they
//!   need: [`app`].
//! - The adapters behind those ports: [`infra`].
//!
//! # Layers
//!
//! ```text
//! docnook (lib, and the command with `cli`) ──> docnook-core
//!
//! docnook-core:   infra ──> app ──> domain
//! ```
//!
//! `domain` is pure: it never touches storage, the network or the clock.
//! `app` reaches the outside world only through its ports. `infra` implements
//! them. The service that is hosted for others is a package of its own,
//! `docnook-server`; the command a user runs locally, including the MCP
//! server that speaks over standard input and output and moves files between
//! the local disk and the hosted service, is this package's binary.
//!
//! # Security
//!
//! - Every call carries a bearer token. The token decides the space, the
//!   actor name written into entries, and whether deleting is allowed.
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
//! - Time is the clock of the writer. When a clock moves backwards, an entry
//!   written later sorts before earlier ones.
//! - Entries that one actor wrote in the same millisecond and that are equal in
//!   every part count as one.
//! - When two writers do opposite things in the same millisecond (add and
//!   remove a link, add and remove the bytes), which one wins is decided by
//!   the order of entries rather than by which was written first: for two
//!   writers, by their actor names; for one writer, by the kind of entry. See
//!   [`domain`].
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

pub use docnook_core::*;
