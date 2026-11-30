//! The use cases: read what they need, decide with [`crate::domain`], record
//! the outcome.
//!
//! What a use case needs from the outside world is a port: a trait declared
//! here, by its consumer, and implemented in [`crate::infra`]. Code here calls
//! ports, never the file system, a process or the environment directly, and
//! names no async runtime: the ports hand back futures, and whoever drives them
//! chooses the runtime. The ports are [`Location`] (the bytes and the entries
//! of one space), [`Clock`] and [`Digester`].
//!
//! [`Library`] is the use cases over one location: `add`, `record`, `get`,
//! `list`, `link`, `unlink` and `remove`. Rules 10 and 11 of the model
//! (`docnook::model`) are carried out here and in the domain, and are not
//! written again below; what follows is what a use case does on top of them.
//!
//! # Flow
//!
//! ```text
//! add(upload{claimed id, size, bytes}, media type, file name, origin, actor)
//!
//!   Digester::digest(bytes) ----> DocumentId::digest
//!     differs from the claimed id, or the size differs: refuse, write nothing
//!   Location::entries(id) -----> Record::fold ------> Record
//!   at = Record::next_at(Clock::now()), and the entries made with it
//!     no time or no entry can be made: refuse, write nothing
//!   inspect(id): Intact | Corrupt | Missing
//!     Intact   -> nothing to write
//!     Corrupt  -> refuse; the bytes are not replaced
//!     Missing  -> Location::create_bytes, then inspect again
//!                   not Intact: refuse, write no entry
//!   content Stored    -> append Origin
//!   otherwise         -> append Added, then Origin (same time)
//!   Location::entries(id) -----> Record::fold ------> Record, returned
//!
//! get(id)       Record::fold; Stored and inspect Intact -> the bytes
//! link, unlink  Record::fold; Stored -> append one entry, read back
//! remove        see the table below
//! ```
//!
//! # Who decides what
//!
//! A use case does not make these judgements itself; it calls the one place
//! that does, and uses the value that comes back.
//!
//! - Which document some bytes are:
//!   [`DocumentId::digest`](crate::domain::DocumentId::digest), run through the
//!   [`Digester`]. The only comparison of a digest outside the check below is
//!   the one between an upload's own digest and the id it claimed.
//! - Whether the bytes stored under an id are intact: `inspect`, a private
//!   function of [`Library`] that reads the stored bytes and compares their
//!   digest with the id. Add (before the write and after it), get and remove
//!   call it; nothing else compares a stored digest.
//! - The time of the next entry:
//!   [`Record::next_at`](crate::domain::Record::next_at).
//! - The state of a document: the [`Content`](crate::domain::Content) that
//!   [`Record::fold`](crate::domain::Record::fold) makes. No use case matches
//!   on an entry's kind to rebuild an order, a set or a state.
//! - Conflicts and partiality: the [`Record`](crate::domain::Record) carries
//!   them and the caller reads them from it. The use cases do not judge them.
//!
//! # What the use cases decide
//!
//! - **Add goes on past conflicts and partiality.** A document with
//!   conflicts, or a partial record, is added to, and the record that comes
//!   back shows them. Add cannot repair a size that disagrees with the first
//!   add's (refusing would not repair it either): the size of the first
//!   `Added` is the one that stays on record, and the disagreement stays in
//!   `conflicts`.
//! - **Add writes one or two entries.** When the content is stored it writes
//!   only an `Origin` (rule 1 of the model); otherwise it writes `Added` and
//!   `Origin`. The two share one time, as one act, and are ordered by the kind
//!   order of entries (`Added` before `Origin`). [`Added::wrote`] says which
//!   was written, and after [`Wrote::OriginOnly`] the media type and file name
//!   of that add were recorded nowhere.
//! - **Add writes its entries after the bytes are known to be intact**, and
//!   after it has made every entry, so that nothing is written when an entry or
//!   its time cannot be made.
//! - **Success follows a read-back.** A use case that writes returns success
//!   only after it has read the entries back and folded them into the record it
//!   returns.
//! - **Get returns bytes only when it can vouch for them.** [`Fetched::Bytes`]
//!   is returned only when the content is stored and the bytes are intact. In
//!   every other case the [`Fetched`] says why: not stored, missing or corrupt.
//! - **Link and unlink write only on a stored document.** Any other content
//!   is a [`LinkError::NotStored`].
//! - **Remove writes its entry before it deletes the bytes.**
//! - **The caller decides the space and the right to delete.** Which location
//!   a call goes to, and whether this caller may remove, are decided before a
//!   use case is called.
//! - **One clock reading and one `next_at` per writing call.** A use case
//!   that writes reads [`Clock::now`] once and asks `next_at` once, and every
//!   entry it writes has that time.
//!
//! What remove does, by what is stored (rows) and what the record says
//! (columns):
//!
//! | bytes \ content | `Stored` | `Removed` | `Absent` |
//! |---|---|---|---|
//! | `Intact` | write `Removed`, delete the bytes: [`Removed::Removed`] | write no entry, delete the bytes (finishes an earlier remove): [`Removed::Completed`] | write `Removed` (nothing was stored before), delete the bytes: [`Removed::Removed`] |
//! | `Missing` | write `Removed`: [`Removed::Removed`] | write nothing: [`Removed::NothingToRemove`] | write nothing: [`Removed::NothingToRemove`] |
//! | `Corrupt` | refuse: [`RemoveError::Corrupt`] | refuse | refuse |
//!
//! The entry is written first because a failure between the two steps then
//! leaves a record that says the document was removed and bytes that are still
//! there; calling remove again finishes the job ([`Removed::Completed`]), and
//! verify sees the bytes as orphaned. The other order could leave a record that
//! says the document is stored while its bytes are gone.
//!
//! # Errors
//!
//! Each use case has an error of its own, and each variant's doc says what it
//! means and how to fix it: [`AddError`], [`GetError`], [`LinkError`] and
//! [`RemoveError`]. `record` and `list` can fail only with a [`LocationError`].
//! Failures of the outside world arrive as [`LocationError`] and
//! [`DigestError`], with the place's own error inside as the source.
//!
//! # Concurrency
//!
//! Entries are appended with no coordination between writers, so the use cases
//! cannot make a read and the writes that follow it one step. Rule 10 orders a
//! writer after what it read, and the Limitations of the crate doc say what
//! writers that did not read each other can still do, including a remove that
//! overlaps an add of the same bytes.

mod library;
mod port;

pub use library::{
    AddError, Added, BytesWrite, Fetched, GetError, Library, LinkError, RemoveError, Removed,
    Upload, Wrote,
};
pub use port::{Clock, Created, DigestError, Digester, Location, LocationError, LocationErrorKind};
