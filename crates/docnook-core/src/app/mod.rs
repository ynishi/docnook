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
//! `list`, `summaries`, `link`, `unlink`, `remove` and `verify`. Rules 10, 11 and 12 of the
//! model (`docnook::model`) are carried out here and in the domain, and are not
//! written again below; what follows is what a use case does on top of them.
//!
//! # Flow
//!
//! Add, get, remove and verify look at the bytes under an id the same way: they
//! call `inspect`, which makes one observation, and the domain's
//! [`ReadFinding::judge`](crate::domain::ReadFinding::judge) turns it, with the
//! [`Content`](crate::domain::Content) of the record, into a
//! [`ReadFinding`](crate::domain::ReadFinding). Each use case then matches the
//! finding to choose what to do, and decides nothing about what the bytes are.
//!
//! ```text
//! add(upload{claimed id, size, bytes}, media type, file name, origin, actor)
//!
//!   Digester::digest(bytes) ----> DocumentId::digest
//!     differs from the claimed id, or the size differs: refuse, write nothing
//!   Location::entries(id) -----> Record::fold ------> Record
//!   at = Record::next_at(Clock::now()), and the entries made with it
//!     no time or no entry can be made: refuse, write nothing
//!   inspect(id), judged against the content: ReadFinding
//!     Healthy | Unexpected  -> the bytes are there; nothing to write
//!     Corrupt               -> refuse; the bytes are not replaced
//!     Absent                -> Location::create_bytes, then inspect and judge again
//!                                Healthy | Unexpected -> go on
//!                                Corrupt | Absent     -> refuse, write no entry
//!   content Stored    -> append Origin
//!   otherwise         -> append Added, then Origin (same time)
//!   Location::entries(id) -----> Record::fold ------> Record, returned
//!
//! get(id)       Record::fold; the record does not say stored -> NotStored, nothing read
//!               otherwise inspect, judge, and the table below
//! link, unlink  Record::fold; Stored -> append one entry, read back
//! remove        inspect, judge, and the table below
//! verify        see the table below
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
//! - Whether the bytes stored under an id match it: `inspect`, a private
//!   function of [`Library`] that makes one call to [`Location::bytes`] and
//!   compares the digest of what it got with the id. It gives an
//!   [`Inspected`](crate::domain::Inspected) that carries the bytes when they
//!   are intact and the [`Version`] of the bytes when they are corrupt. Add
//!   (before the write and after it), get, remove and verify call it; nothing
//!   else compares a stored digest.
//! - What that means given the record:
//!   [`ReadFinding::judge`](crate::domain::ReadFinding::judge) for a read and
//!   [`SizeFinding::judge`](crate::domain::SizeFinding::judge) for a size. Both
//!   are in the domain, and the table of their rows is in the
//!   [`domain`](crate::domain) module doc. Whether the record says there should
//!   be bytes is decided only by
//!   [`Expectation::of`](crate::domain::Expectation::of). A use case matches the
//!   findings that come back to choose an action, and does not match a
//!   [`Content`](crate::domain::Content) to classify bytes.
//! - Which documents a verify reads and which it only sizes:
//!   [`Level::check`](crate::domain::Level::check).
//! - Whether a verify found something that needs a person's attention:
//!   [`Report::verdict`], whose value is a [`Verdict`]. It is part of the shape of a
//!   report (`docnook_core::api::ReportDto`), so a command's exit code and a tool's
//!   answer read it and do not look at the lines to decide again.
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
//!   `Origin`. Which of the two is a question about the entry, not about the
//!   bytes, so add asks [`Expectation::of`](crate::domain::Expectation::of)
//!   whether the record says stored and nothing else. The
//!   two share one time, as one act, and are ordered by the kind order of
//!   entries (`Added` before `Origin`). [`Added::wrote`] says which was
//!   written, and after [`Wrote::OriginOnly`] the media type and file name of
//!   that add were recorded nowhere.
//! - **Add writes its entries after the bytes are known to be intact**, and
//!   after it has made every entry, so that nothing is written when an entry or
//!   its time cannot be made.
//! - **Success follows a read-back.** A use case that writes returns success
//!   only after it has read the entries back and folded them into the record it
//!   returns.
//! - **Get returns bytes only when it can vouch for them.** [`Fetched::Bytes`]
//!   is returned only when the content is stored and the bytes are intact, and
//!   it carries the add that content states, so that a caller needs no second
//!   read of the record for the media type of the bytes. In
//!   every other case the [`Fetched`] says why: not stored, missing or corrupt.
//! - **Link and unlink write only on a stored document.** Any other content
//!   is a [`LinkError::NotStored`].
//! - **Remove writes its entry before it deletes the bytes.**
//! - **Verify reports every document and moves only what a hash proved
//!   wrong.** See below.
//! - **The caller decides the space and the right to delete.** Which location
//!   a call goes to, and whether this caller may remove or set aside, are
//!   decided before a use case is called.
//! - **One clock reading per call, and one `next_at` for each document written
//!   to.** A use case reads [`Clock::now`] once, and asks `next_at` once for
//!   each document it writes entries about. Every entry it writes about that
//!   document in the call has that time. Add, link and remove write about one
//!   document; verify writes about each document it sets aside.
//!
//! What remove does, by the finding of the read (`Healthy` when the record
//! says stored and the bytes are intact):
//!
//! | finding | remove |
//! |---|---|
//! | `Healthy`, or `Unexpected(Unrecorded, _)` (no stored add, or set aside) | write `Removed`, delete the bytes: [`Removed::Removed`] |
//! | `Unexpected(UnfinishedRemoval(_), _)` | write no entry, delete the bytes (finishes an earlier remove): [`Removed::Completed`] |
//! | `Absent(Missing(_))` | write `Removed`: [`Removed::Removed`] |
//! | `Absent(NotStored(_))` | write nothing: [`Removed::NothingToRemove`] |
//! | `Corrupt(_)` | refuse: [`RemoveError::Corrupt`]; verify sets the bytes aside |
//!
//! The entry is written first because a failure between the two steps then
//! leaves a record that says the document was removed and bytes that are still
//! there; calling remove again finishes the job ([`Removed::Completed`]), and
//! verify sees the bytes as unexpected. The other order could leave a record
//! that says the document is stored while its bytes are gone.
//!
//! What get answers, by the finding of the read:
//!
//! | finding | get |
//! |---|---|
//! | `Healthy(bytes)` | [`Fetched::Bytes`], with the add the record states (`added`) |
//! | `Absent(Missing(add))` | [`Fetched::Missing`] |
//! | `Corrupt(c)` where the record said stored (`c.was`) | [`Fetched::Corrupt`] |
//! | `Corrupt(c)` where it did not, `Unexpected(..)`, `Absent(NotStored(_))` | [`Fetched::NotStored`] with the content |
//!
//! Every row of the last line gives [`Fetched::NotStored`] with the content of
//! the record, whatever was read, so a get whose record does not say stored
//! answers it without reading. The shortcut follows from the table; a test
//! checks that every observation judged under every such content agrees with
//! it.
//!
//! # Verify
//!
//! ```text
//! verify(level, set_aside: No | Yes(actor)) -> Report, one Line for each document
//!
//!   now = Clock::now()                                   once
//!   ids = Location::documents(), sorted, each once       failure: VerifyError
//!   for each id:
//!     r1 = record(id)
//!     observe: level.check(id) -> Read: inspect | Size: Location::size
//!     r2 = record(id)
//!     r1 != r2: observe once more against r2; still different: Unchecked(Changing)
//!     Read -> ReadFinding::judge(observed, r2.content())
//!     Size -> SizeFinding::judge(observed, r2.content())
//!     a failed read or digest: Unchecked, and on to the next id
//!
//!     a Read finding Corrupt, and set_aside Yes(actor):
//!       at, entry = r2.next_at(now), SetAside { actual }   cannot: NotTried, nothing moved
//!       Location::set_aside(id, the version that was read)  fails: Indeterminate
//!         Moved   -> append the entry                       fails: MovedUnrecorded
//!                    Attempt::Moved
//!         Changed -> Attempt::Changed   (another version is there; nothing moved)
//!         Gone    -> Attempt::Gone      (nothing there; nothing moved)
//!       Line::SetAsideTried
//!     anything else: Line::Found
//! ```
//!
//! - **Nothing is set aside by a size.** A size cannot prove bytes wrong, so a
//!   `SizeMismatch` is reported and a read settles it. Only a corrupt read,
//!   which the hash proves, is acted on.
//! - **The bytes move before the entry is written, and the entry is written
//!   only when they moved.** An entry states only what happened: after
//!   `Changed` or `Gone` there is none. The entry is made before the move, so
//!   that a time or an entry that cannot be made moves nothing.
//! - **The move is conditional on what was read.** The version comes from the
//!   same call that read the bytes, and the location takes off only bytes of
//!   the content that was read, so bytes of another content written after the
//!   read are not moved. See [`Location::set_aside`].
//! - **Set-aside bytes are not deleted.** After `MovedUnrecorded` they are
//!   under the name of the set-aside, and after `Indeterminate` under their
//!   name, under that one, or under both; no entry says they were set aside.
//!   The next verify says which: the same corrupt bytes, or `Missing` or
//!   `NotStored`, or, for a document no entry names, no line at all, since the
//!   location no longer lists it. The Limitations of the crate doc have the
//!   rest.
//! - **A concurrent add can land just after a move.** An add that sees the
//!   bytes missing writes the right bytes and an `Added`. When that `Added`
//!   has the same millisecond as the set-aside entry, or a clock behind it,
//!   the set-aside sorts after it: the content is then `SetAside` while the
//!   bytes are intact, the next verify reports `Unrecorded`, and adding the
//!   same bytes again makes the document stored.
//! - **The time of a set-aside entry** comes from `next_at` with the one `now`
//!   of the call, asked for each document set aside. In a long verify an entry
//!   can be dated before the moment the bytes moved; `next_at` keeps it after
//!   every entry that was read, so the order does not break.
//!
//! # Errors
//!
//! Each use case has an error of its own, and each variant's doc says what it
//! means and how to fix it: [`AddError`], [`GetError`], [`LinkError`],
//! [`RemoveError`] and [`VerifyError`]. `record`, `list` and `summaries` can fail
//! only with a [`LocationError`]. Failures of the outside world arrive as
//! [`LocationError`] and [`DigestError`], with the place's own error inside as
//! the source. A verify turns the failures of one document into its line
//! ([`VerifyItemError`], [`Attempt`]) and fails only when the documents cannot
//! be listed.
//!
//! # Concurrency
//!
//! Entries are appended with no coordination between writers, so the use cases
//! cannot make a read and the writes that follow it one step. Rule 10 orders a
//! writer after what it read, and the Limitations of the crate doc say what
//! writers that did not read each other can still do, including a remove that
//! overlaps an add of the same bytes. A verify reads a document's record before
//! and after it looks at the bytes and tries once more when the two differ, so
//! that a finding is judged against the record it was made under; what still
//! gets through is a document that changes between the second read and the end
//! of the call, and it is reported as it was.

mod library;
mod page;
mod port;
mod verify;

pub use library::{
    AddError, Added, BytesWrite, Fetched, GetError, Library, LinkError, RemoveError, Removed,
    Upload, Wrote,
};
pub use page::{Next, Page, PageSize, PageSizeError, Start};
pub use port::{
    Clock, Created, DigestError, Digester, Location, LocationError, LocationErrorKind,
    SetAsideOutcome, Stored, Version,
};
pub use verify::{
    Attempt, Counts, Line, Report, SetAside, SetAsideError, Verdict, VerifyError, VerifyItemError,
};
