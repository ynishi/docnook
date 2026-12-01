//! The types of the problem, and the rules of their values, in its own words.
//!
//! Pure: nothing here touches the file system, a process, the environment, the
//! network, the clock or a random source. A value that comes from outside
//! (a file's contents, the current time) is passed in by the caller.
//! A value with rules is a type, not a `String`: an enum for a closed set,
//! a newtype that checks its input for anything else.
//!
//! Rules 3 and 9 of the model name this module for their detail: the total
//! order of entries and what a partial record means are written below. Rule 10
//! names [`Record::next_at`], which decides the time of the next entry.
//!
//! The types describe one document and what is known about it. A document is its
//! bytes, named by [`DocumentId`] and pointed at by [`DocumentRef`]. Everything
//! else is an [`Entry`], one immutable statement about it, and a [`Record`] is
//! what [`Record::fold`] makes of all the entries found for a document. The
//! domain keeps no serde form and no storage format: how an entry is stored is
//! decided where stored items are decoded, outside this module, and what comes
//! out of that decoding is a [`Decoded`].
//!
//! # Flow
//!
//! ```text
//! Record::fold(document, items)                  never fails, never panics
//!
//!   items ---> Unreadable --> ordered by (raw, why), equal ones once --> unreadable()
//!         \--> Entry ------> ordered by the total order, equal ones once
//!                              |- other document --> conflicts(): Foreign (not applied)
//!                              `- this document  --> applied in order:
//!
//!   Added(a)        additions += a
//!                   size differs from the first addition --> conflicts(): SizeDisagrees
//!                   content Absent, Removed or SetAside --> Stored(a)   (even if the size differs)
//!                   content Stored                      --> unchanged
//!   Origin(o)       origins += o
//!   LinkAdded(u)    links += u if absent (its place does not move if present)
//!   LinkRemoved(u)  links -= u if present
//!   Removed(r)      removals += r
//!                   content Stored(s)   --> Removed { removal: r, was: Some(s) }
//!                   content Absent      --> Removed { removal: r, was: None }
//!                   content SetAside(n) --> Removed { removal: r, was: n.was }
//!                   content Removed     --> unchanged (the first removal stays shown)
//!   SetAside { actual }
//!                   set_asides += actual
//!                   content Stored(s) --> SetAside { set_aside: actual, was: Some(s) }
//!                   content Absent    --> SetAside { set_aside: actual, was: None }
//!                   content Removed   --> unchanged
//!                   content SetAside  --> unchanged (the first set-aside stays shown)
//!   Unknown { .. }  unknown += the whole entry
//!
//!   completeness(): Partial when unknown() or unreadable() holds anything
//!
//!   last_at()       the latest time among the entries of this document that
//!                   were applied, Unknown ones included; Foreign and
//!                   Unreadable are not counted
//!   next_at(now)    now if after last_at(), else last_at() + 1 ms
//!                   (no last_at(): now) --> Err(TimeError::Exhausted) at i64::MAX
//! ```
//!
//! # What a check finds
//!
//! A check of the bytes stored under a document's id makes one observation:
//! it reads them and hashes what it read ([`Inspected`]), or it only asks how
//! long they are ([`Measured`]). What the observation means is decided against what
//! the record says about the bytes, and only by [`ReadFinding::judge`] and
//! [`SizeFinding::judge`]; nothing else puts an observation and a [`Content`]
//! together. Whether the record says there should be bytes is decided only by
//! [`Expectation::of`], which is the one match on [`Content`] for that
//! question, and what the two judges share is decided there too.
//!
//! ```text
//! Expectation::of(content)
//!   Stored(add)                                      --> Stored(add)
//!   Absent | Removed(r) | SetAside(n)                --> NotExpected(content)
//!
//! observed \ expectation   Stored(add)                    NotExpected(content)
//!   no bytes (Missing)     Absent(Missing(add))           Absent(NotStored(content))
//!   bytes there (Intact,   per observation, below         Unexpected(why, ..)
//!     or Size(n))                                           why: Removed(r)         --> UnfinishedRemoval(r)
//!                                                                Absent | SetAside  --> Unrecorded
//!
//! per observation, for Stored(add)
//!   Read   Intact(i)                      --> Healthy(i)
//!   Read   Corrupt { actual, held }       --> Corrupt { actual, was: content, held }   (whatever the content)
//!   Size   Size(n), n == add's size       --> Healthy
//!   Size   Size(n), n != add's size       --> SizeMismatch { stored: n, recorded: add }
//! ```
//!
//! Every observation and every content gives exactly one finding, so a verify
//! has one line for each document it was given. A read cannot give a size
//! mismatch and a size cannot give a corrupt: [`ReadFinding`] and
//! [`SizeFinding`] are two types, and neither holds a variant that cannot
//! happen to it.
//!
//! - [`Corruption`] keeps the whole `was` content, so the record's column is
//!   not lost: when `was` is `Stored`, the right bytes added again restore the
//!   document; otherwise setting the corrupt bytes aside loses nothing.
//! - Only a corrupt read, which the hash proves, is a reason to move bytes. A
//!   size mismatch is reported and asks for a read.
//! - `Unrecorded` is bytes that are intact while the record does not say they
//!   are stored: an add in progress, an add that failed after the bytes were
//!   written, or an add that came after the bytes were set aside. It is
//!   reported and nothing is done about it.
//!
//! [`Level::check`] decides which ids are read and which are only sized:
//! `Exists` sizes every id, `Content` reads every id, and `Sample` reads the
//! ids of one part ([`Sample::new`] `(part, of)`, `part < of`) and sizes the
//! rest. An id is in a part when its first 8 bytes, read as a big-endian
//! unsigned number, leave `part` when divided by `of`; the parts `0..of`
//! together read every id once.
//!
//! # Invariants
//!
//! What each type keeps. A struct has private fields and is made only by its
//! checked constructor; [`Recorded`], [`Removal`], [`SetAsideNote`] and
//! [`Record`] have no public
//! constructor and are made only by the fold, and [`Corruption`] has none and is
//! made only by [`ReadFinding::judge`]. [`Sample`] is made only by
//! [`Sample::new`], which refuses a part that is not one of the parts.
//! [`Addition`] and [`Unreadable`]
//! have a public `new` because the types they are made of have already checked
//! everything there is to check. An enum ([`Origin`], [`EntryKind`],
//! [`UnreadableWhy`], [`Decoded`], [`Content`], [`Completeness`], [`Conflict`],
//! the findings ([`ReadFinding`], [`SizeFinding`], [`Finding`], [`Inspected`],
//! [`Measured`], [`Expectation`], [`Absence`], [`Presence`], [`Unexpected`]), [`Level`],
//! [`Check`], the error enums ([`TimeError`] among them) and [`ValueName`]) is
//! open to construction, since its
//! variants and their contents are public. What keeps it sound is the type of
//! its contents (a checked newtype, or a [`Recorded`] or [`Removal`] that only
//! the fold makes) and the private fields of [`Record`]. A [`Content`] or a
//! [`Conflict`] can be built by anyone, but only the fold puts one in a
//! [`Record`]. Every type derives `Clone`, `Debug`, `PartialEq`, `Eq`,
//! `PartialOrd`, `Ord` and `Hash`, and `Ord` follows the order in which fields
//! and variants are declared. The error enums and [`SampleError`] derive them
//! too.
//!
//! The rule of each value is written in the doc of its type:
//!
//! - [`DocumentId`] names a document by the digest of its bytes, which
//!   [`DocumentId::digest`] computes; [`DocumentRef`] is how text outside
//!   points at it.
//! - [`Timestamp`] is a point in time.
//! - [`Actor`] is the name a writer is recorded under.
//! - [`Uri`] is a link target.
//! - [`FetchedUrl`] is the address a document was fetched from.
//! - [`MediaType`] is what kind of bytes a document holds.
//! - [`FileName`] is the name a file had when it was added.
//! - [`ByteSize`] is a size in bytes.
//! - [`Tool`] is the program that derived a document.
//! - [`Reason`] is why a document's bytes were removed.
//! - [`UnknownKind`] is the name of an entry kind this version does not know.
//! - [`Addition`] is the fact one add states: a size, a media type and an
//!   optional file name.
//! - [`Entry`] is a document, a time, an actor and an [`EntryKind`], made by
//!   [`Entry::new`]. A derived [`Origin`] cannot name its own document as its
//!   source.
//! - [`Unreadable`] is the bytes of a stored item exactly as stored, with the
//!   [`UnreadableWhy`]. The domain holds them and compares them without reading
//!   them.
//!
//! A constructor that checks several rules reports the first that fails, in
//! this order: empty, length, characters, shape. A `FromStr` for an id checks
//! the prefix, then the length, then the digits.
//!
//! ## The total order of entries
//!
//! [`Entry`] is ordered by (document, time, actor, kind), each compared in turn.
//! Entries of one document and one millisecond are first ordered by the actor's
//! name as a string. The kind matters only when document, time and actor are all
//! equal, and then the order is the order in which the variants of [`EntryKind`]
//! are declared: `Added`, `Origin`, `LinkAdded`, `LinkRemoved`, `Removed`,
//! `SetAside`, `Unknown`. Two entries of the same kind are compared by their contents, and
//! the variants of [`Origin`] go `Fetched`, `Derived`, `ByHand`.
//!
//! Variants are never reordered. A new kind is added just before `Unknown`,
//! and the entries that were `Unknown` before it was known may then sort
//! differently among entries of the same time and actor.
//!
//! Entries that are equal in all four parts cannot be told apart and count as
//! one. Only [`Record::fold`] is to use this order and this equality; a caller
//! does not match on [`EntryKind`] to rebuild an order, a set or a state.
//!
//! ## Identity by stored bytes
//!
//! A known kind is compared as a domain value, so its place in the order and
//! its equality do not depend on how it was stored. The payload of
//! [`EntryKind::Unknown`] and the bytes of an [`Unreadable`] are opaque and are
//! compared as bytes, so the same fact stored in two encodings counts as two
//! items. A link is the same as another link only when the strings are equal;
//! `LinkRemoved` takes off only a link with the text that was added.
//!
//! ## What a record holds
//!
//! The record is the same for the same set of items whatever their order and
//! however often one is repeated. Origins and links do not depend on the state
//! of the content: a document with no add can have them, and its content is
//! then `Absent`. The size of every add is compared with the size of the
//! first add, so a re-add after a removal cannot hide a disagreement. No add,
//! removal, set-aside, unreadable item or unknown entry is dropped: a set-aside
//! that does not change the content (after a removal, or after another
//! set-aside) is still in [`Record::set_asides`]. A [`Conflict::SizeDisagrees`]
//! is a fact that must not be missed; what a caller does with a document that has
//! conflicts is for the caller to decide.
//!
//! # Errors
//!
//! [`Record::fold`] returns no error. The other errors are returned by the
//! constructors, the parsers and [`Record::next_at`].
//!
//! - [`IdError`], from the `FromStr` of [`DocumentId`] and [`DocumentRef`]: the
//!   text is not an id or a reference. `MissingPrefix` means the text does not
//!   start with the prefix of that form; `WrongLength` means the part after the
//!   prefix is not the length of a digest, and says how long it was;
//!   `NotLowerHex` means a byte is not a lowercase hex digit and gives its
//!   position in the whole text. Fix it by writing the text as the doc of
//!   [`DocumentId`] or [`DocumentRef`] gives it.
//! - [`ValueError`], from the constructors of the value types: the value breaks
//!   the rule of its type. `what` names the value ([`ValueName`]); `Empty`,
//!   `TooLong { max, found }`, `Forbidden { at }` (the byte position of the
//!   first character the type does not allow) and `Malformed { expected }`
//!   (every character is allowed but they are not put together as the type
//!   needs) say how. Fix it by meeting the rule in the doc of the type `what`
//!   names. A [`FetchedUrl`] reports `Uri` when its text breaks the rules of a
//!   [`Uri`], and `FetchedUrl` when only its own rules, given in its doc, are
//!   broken.
//! - [`EntryError`], from [`Entry::new`]: `DerivedFromSelf` means a derived
//!   origin names the entry's own document. Fix it by passing the id of the
//!   document the bytes were derived from.
//! - [`TimeError`], from [`Record::next_at`]: `Exhausted { last }` means the
//!   last entry read is at the largest time a [`Timestamp`] holds, so no entry
//!   can follow it. Either the writer's clock or the time of a stored entry is
//!   wrong. Fix it at the source of that time; nothing is written until then.
//! - [`SampleError`], from [`Sample::new`]: `NoParts` means `of` is zero, and
//!   `PartOutOfRange { part, of }` means `part` is not less than `of`. Fix it by
//!   asking for one part of one or more, counting parts from zero.
//!
//! An item that fails one of these when it is decoded is not lost: it becomes an
//! [`Unreadable`] with the error as its [`UnreadableWhy`].
//!
//! # The mapper contract
//!
//! The boundary that turns stored items into [`Decoded`] values, called the
//! mapper here, owes the domain five things.
//!
//! 1. It returns one [`Decoded`] for each stored item. It drops none and does not
//!    fail as a whole because one item is bad.
//! 2. An item that cannot be read becomes an [`Unreadable`], with its raw bytes
//!    and the reason.
//! 3. It never makes an `Unknown` of a kind name it knows. An `Unknown` is made
//!    only when the name matches none of the names it knows. The name
//!    `set_aside` is one it knows: an item of that kind is an
//!    [`EntryKind::SetAside`], and one that an earlier version kept as an
//!    `Unknown` is read as one now.
//! 4. The payload of an `Unknown` and the raw bytes of an [`Unreadable`] are given
//!    as stored, not reformatted.
//! 5. A fold is given only the items found in that document's place. An
//!    [`Unreadable`] has no document, so the fold cannot tell whether it belongs
//!    to another one.
//!
//! # What `Partial` means
//!
//! [`Completeness::Partial`] says that some item was unreadable or of an
//! unknown kind. Every accessor of [`Record`] (`content`, `additions`,
//! `removals`, `set_asides`, `origins`, `primary_origin`, `links`, `conflicts`
//! and `last_at`)
//! is then the result of the entries this version could read and nothing more.
//! An item that was not read may have been one that changes the state, or one
//! that shows a disagreement. The time of an unreadable item is not counted in
//! `last_at`, so the time [`Record::next_at`] gives can come before an item
//! that could not be read. A caller that shows or acts on a partial record says that it is
//! partial, and passes the unknown entries and the unreadable items on
//! unchanged.

mod entry;
mod error;
mod finding;
mod id;
mod record;
mod value;

pub use entry::{Addition, Entry, EntryKind, Origin};
pub use error::{EntryError, IdError, TimeError, ValueError, ValueName};
pub use finding::{
    Absence, Check, Corruption, Expectation, Finding, Inspected, Level, Measured, Presence,
    ReadFinding, Sample, SampleError, SizeFinding, Unexpected,
};
pub use id::{DocumentId, DocumentRef};
pub use record::{
    Completeness, Conflict, Content, Decoded, Record, Recorded, Removal, SetAsideNote, Unreadable,
    UnreadableWhy,
};
pub use value::{
    Actor, ByteSize, FetchedUrl, FileName, MediaType, Reason, Timestamp, Tool, UnknownKind, Uri,
};
