//! The words and the rules of the model.
//!
//! This module holds only documentation. It is the one place where the words
//! docnook uses and the rules it keeps are stated; everywhere else links here
//! and writes only what its own site adds.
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
//!   bucket at one provider. A place is given as a `Location` only when it can
//!   keep the guarantees of the port, under conditions its adapter states and,
//!   where it can, checks when it is built. The crate `docnook-store` holds
//!   the adapters for Amazon S3, Backblaze B2 and Google Cloud Storage.
//! - **Space**: a closed set of documents. Which space a call reaches is
//!   decided by the credential, never by an argument.
//! - **Verify**: checking what is stored against what should be stored, per
//!   location.
//! - **Set aside**: to move bytes that do not hash to the name they are stored
//!   under to where that name does not reach, keeping them whole. Rule 12.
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
//!   set aside  bytes that did not match their name were moved out of its way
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
//!    by the order in which they are read; it is defined in
//!    [`domain`](crate::domain).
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
//!    is written in [`domain`](crate::domain).
//! 10. The time of an entry a writer writes about a document is later than
//!     the time of every entry the writer read about that document: the later
//!     of the clock's time and one millisecond after the last entry read. When
//!     no later time exists, nothing is written. Writers that wrote without
//!     reading each other's entries are not ordered by this; what remains is
//!     in [Limitations](crate#limitations). Owner: the domain,
//!     [`Record::next_at`](docnook_core::domain::Record::next_at).
//! 11. Bytes are accepted only when they match the id and the size they were
//!     offered under, and an add succeeds only when the bytes read back from
//!     the location hash to that id. Bytes already in a location are never
//!     replaced; taking bytes off their name is rule 12 and nothing else. Bytes
//!     that do not hash to their id are not handed to a reader. Owner: the use
//!     cases, [`Library`](docnook_core::app::Library); never replacing is also
//!     what the port guarantees,
//!     [`Location::create_bytes`](docnook_core::app::Location::create_bytes):
//!     bytes that were under an id before the call are what is read under it
//!     during the call and after, and only a call that found nothing there
//!     answers that it stored.
//! 12. Bytes that a verify finds under a name they do not hash to are set aside:
//!     moved to where the name does not reach, and only while they are still
//!     what was read. They are not deleted and nothing is written over them,
//!     and an entry saying so is written only when they were moved. A document
//!     whose bytes were set aside comes back when the right bytes are added.
//!     Owner: the use case
//!     [`Library::verify`](docnook_core::app::Library::verify), which decides
//!     what is moved and writes the entry; the port,
//!     [`Location::set_aside`](docnook_core::app::Location::set_aside), which
//!     takes off only bytes with the content that was read, keeps them whole
//!     under another name, and answers by what the name holds when it
//!     returns, never with the bytes that were read left on it; and the
//!     fold,
//!     [`Record::fold`](docnook_core::domain::Record::fold), which says what
//!     the entry does to the record.
//!
//! A decided exception: a document keeps a natural key. A document has no
//! surrogate key, no number or random id that stands for it; the SHA-256 of
//! its bytes is its identity. Its bytes never change, and a second key for
//! the same bytes would make one file two documents, which rule 1 forbids. The
//! one thing that changes over time is the record, and the record is not
//! stored (rule 3), so nothing that is stored needs a key apart from its
//! content.
