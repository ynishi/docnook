//! The record of a document: the fold of its entries.

use std::collections::BTreeSet;

use super::entry::{Addition, Entry, EntryKind, Origin};
use super::error::{EntryError, IdError, TimeError, ValueError};
use super::id::DocumentId;
use super::value::{Actor, ByteSize, Reason, Timestamp, Uri};

/// A stored item that could not be read as an entry, kept as it was stored.
///
/// The raw bytes are opaque to the domain: they are held and compared, never
/// parsed (so this is not the parsing of an outside format, which belongs to
/// the boundary that decodes stored items). Two unreadable items are the same
/// when their bytes and reasons are equal, which is a comparison of what was
/// stored, not of what it meant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Unreadable {
    raw: Vec<u8>,
    why: UnreadableWhy,
}

impl Unreadable {
    /// Keeps `raw` exactly as stored, with the reason it could not be read.
    #[must_use]
    pub fn new(raw: Vec<u8>, why: UnreadableWhy) -> Self {
        Self { raw, why }
    }

    /// The bytes as stored.
    #[must_use]
    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// Why the item could not be read.
    #[must_use]
    pub fn why(&self) -> &UnreadableWhy {
        &self.why
    }
}

/// Why a stored item is unreadable.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum UnreadableWhy {
    /// The bytes are not in the stored form at all.
    Undecodable,
    /// A stored id or reference is not valid.
    Id(IdError),
    /// A stored value breaks the rules of its type.
    Value(ValueError),
    /// The stored fields do not make a well-formed entry.
    Entry(EntryError),
}

/// The result of reading one stored item. This is what a fold takes in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Decoded {
    /// The item is a well-formed entry.
    Entry(Entry),
    /// The item could not be read; it is kept so it can be reported.
    Unreadable(Unreadable),
}

/// A fact an entry stated, with when and by whom.
///
/// Only a fold makes one, so each is a fact that an entry really stated.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Recorded<T> {
    at: Timestamp,
    actor: Actor,
    value: T,
}

impl<T> Recorded<T> {
    fn new(at: Timestamp, actor: Actor, value: T) -> Self {
        Self { at, actor, value }
    }

    /// When the entry that stated this was written.
    #[must_use]
    pub fn at(&self) -> &Timestamp {
        &self.at
    }

    /// Who wrote that entry.
    #[must_use]
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// The fact.
    #[must_use]
    pub fn value(&self) -> &T {
        &self.value
    }
}

/// A removal: the fact that the bytes were removed, and what was there before.
///
/// Only a fold makes one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Removal {
    removal: Recorded<Reason>,
    was: Option<Recorded<Addition>>,
}

impl Removal {
    /// The removal itself: the reason, and when and by whom.
    #[must_use]
    pub fn removal(&self) -> &Recorded<Reason> {
        &self.removal
    }

    /// What was stored when the removal took effect, or `None` when no add
    /// had been seen.
    #[must_use]
    pub fn was(&self) -> Option<&Recorded<Addition>> {
        self.was.as_ref()
    }
}

/// A set-aside: the fact that bytes that did not match the document's name were
/// moved out of the way, and what was stored before.
///
/// Only a fold makes one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SetAsideNote {
    set_aside: Recorded<DocumentId>,
    was: Option<Recorded<Addition>>,
}

impl SetAsideNote {
    /// The set-aside itself: the id the moved bytes hash to, and when and by
    /// whom it was recorded.
    #[must_use]
    pub fn set_aside(&self) -> &Recorded<DocumentId> {
        &self.set_aside
    }

    /// What was stored when the set-aside took effect, or `None` when no add
    /// had been seen. A removal that came before is not here: a set-aside
    /// after a removal changes nothing.
    #[must_use]
    pub fn was(&self) -> Option<&Recorded<Addition>> {
        self.was.as_ref()
    }
}

/// The state of a document's bytes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Content {
    /// No add and no removal has been seen.
    Absent,
    /// The bytes are stored, as this add stated.
    Stored(Recorded<Addition>),
    /// The bytes were removed. A removal that follows another is not shown
    /// here; the first one is.
    Removed(Removal),
    /// The bytes under the name did not match it and were set aside. A
    /// set-aside that follows another is not shown here; the first one is.
    SetAside(SetAsideNote),
}

/// Whether the record accounts for everything that was stored.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Completeness {
    /// Every stored item was read and understood.
    Complete,
    /// Some item was unreadable or of a kind this version does not know, so
    /// the rest of the record was computed without it. See the
    /// [`domain`](super) module doc for what that means for each accessor.
    Partial,
}

/// A disagreement between facts, kept as a value so that it can be shown.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Conflict {
    /// An entry about a different document was found among this document's
    /// items. It was not applied.
    Foreign(Entry),
    /// An add states a size different from the first add's.
    SizeDisagrees {
        /// The size the first add stated.
        first: ByteSize,
        /// The entry whose add disagrees.
        entry: Entry,
    },
}

/// What is known about one document besides its bytes: the fold of its
/// entries in their total order.
///
/// Made only by [`Record::fold`], never stored, and the same for the same set
/// of items in any order and with any repetition. The ASCII diagram of the
/// fold and what each accessor means are in the [`domain`](super) module doc.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Record {
    document: DocumentId,
    content: Content,
    additions: Vec<Recorded<Addition>>,
    removals: Vec<Recorded<Reason>>,
    set_asides: Vec<Recorded<DocumentId>>,
    origins: Vec<Recorded<Origin>>,
    links: Vec<Uri>,
    unknown: Vec<Entry>,
    unreadable: Vec<Unreadable>,
    conflicts: Vec<Conflict>,
    last_at: Option<Timestamp>,
}

impl Record {
    /// Folds the stored items of `document` into its record.
    ///
    /// It does not fail and does not panic. Entries are put in their total
    /// order with equal ones counted once, then applied one by one; items that
    /// are unreadable are ordered the same way and kept. The input order and
    /// repetition do not change the result. The caller passes only the items
    /// found in this document's place (see the mapper contract in the
    /// [`domain`](super) module doc).
    #[must_use]
    pub fn fold(document: DocumentId, items: impl IntoIterator<Item = Decoded>) -> Record {
        let mut entries: BTreeSet<Entry> = BTreeSet::new();
        let mut unreadable: BTreeSet<Unreadable> = BTreeSet::new();
        for item in items {
            match item {
                Decoded::Entry(entry) => {
                    entries.insert(entry);
                }
                Decoded::Unreadable(item) => {
                    unreadable.insert(item);
                }
            }
        }

        let mut content = Content::Absent;
        let mut additions: Vec<Recorded<Addition>> = Vec::new();
        let mut removals: Vec<Recorded<Reason>> = Vec::new();
        let mut set_asides: Vec<Recorded<DocumentId>> = Vec::new();
        let mut origins: Vec<Recorded<Origin>> = Vec::new();
        let mut links: Vec<Uri> = Vec::new();
        let mut unknown: Vec<Entry> = Vec::new();
        let mut foreign: Vec<Conflict> = Vec::new();
        let mut size_conflicts: Vec<Conflict> = Vec::new();
        let mut last_at: Option<Timestamp> = None;

        for entry in entries {
            if *entry.document() != document {
                foreign.push(Conflict::Foreign(entry));
                continue;
            }
            let at = entry.at().clone();
            if last_at.as_ref().is_none_or(|last| *last < at) {
                last_at = Some(at.clone());
            }
            let actor = entry.actor().clone();
            match entry.kind() {
                EntryKind::Added(addition) => {
                    if let Some(first) = additions.first()
                        && first.value().size() != addition.size()
                    {
                        size_conflicts.push(Conflict::SizeDisagrees {
                            first: first.value().size().clone(),
                            entry: entry.clone(),
                        });
                    }
                    let recorded = Recorded::new(at, actor, addition.clone());
                    match &content {
                        Content::Stored(_) => {}
                        Content::Absent | Content::Removed(_) | Content::SetAside(_) => {
                            content = Content::Stored(recorded.clone());
                        }
                    }
                    additions.push(recorded);
                }
                EntryKind::Origin(origin) => {
                    origins.push(Recorded::new(at, actor, origin.clone()));
                }
                EntryKind::LinkAdded(uri) => {
                    if !links.contains(uri) {
                        links.push(uri.clone());
                    }
                }
                EntryKind::LinkRemoved(uri) => {
                    links.retain(|link| link != uri);
                }
                EntryKind::Removed(reason) => {
                    let recorded = Recorded::new(at, actor, reason.clone());
                    removals.push(recorded.clone());
                    match &content {
                        Content::Stored(stored) => {
                            content = Content::Removed(Removal {
                                removal: recorded,
                                was: Some(stored.clone()),
                            });
                        }
                        Content::Absent => {
                            content = Content::Removed(Removal {
                                removal: recorded,
                                was: None,
                            });
                        }
                        Content::SetAside(note) => {
                            content = Content::Removed(Removal {
                                removal: recorded,
                                was: note.was.clone(),
                            });
                        }
                        Content::Removed(_) => {}
                    }
                }
                EntryKind::SetAside { actual } => {
                    let recorded = Recorded::new(at, actor, actual.clone());
                    set_asides.push(recorded.clone());
                    match &content {
                        Content::Stored(stored) => {
                            content = Content::SetAside(SetAsideNote {
                                set_aside: recorded,
                                was: Some(stored.clone()),
                            });
                        }
                        Content::Absent => {
                            content = Content::SetAside(SetAsideNote {
                                set_aside: recorded,
                                was: None,
                            });
                        }
                        Content::Removed(_) | Content::SetAside(_) => {}
                    }
                }
                EntryKind::Unknown { .. } => {
                    unknown.push(entry.clone());
                }
            }
        }

        let mut conflicts = foreign;
        conflicts.extend(size_conflicts);
        Record {
            document,
            content,
            additions,
            removals,
            set_asides,
            origins,
            links,
            unknown,
            unreadable: unreadable.into_iter().collect(),
            conflicts,
            last_at,
        }
    }

    /// The document the record is about.
    #[must_use]
    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    /// [`Completeness::Partial`] when any item was unreadable or of an
    /// unknown kind.
    #[must_use]
    pub fn completeness(&self) -> Completeness {
        if self.unknown.is_empty() && self.unreadable.is_empty() {
            Completeness::Complete
        } else {
            Completeness::Partial
        }
    }

    /// The state of the bytes.
    #[must_use]
    pub fn content(&self) -> &Content {
        &self.content
    }

    /// Every add, in order. A later add is kept even when it repeats an
    /// earlier one with other details.
    #[must_use]
    pub fn additions(&self) -> &[Recorded<Addition>] {
        &self.additions
    }

    /// Every removal, in order, including those before a later add.
    #[must_use]
    pub fn removals(&self) -> &[Recorded<Reason>] {
        &self.removals
    }

    /// Every set-aside, in order: the id each set of moved bytes hashes to,
    /// including those that came after a removal or another set-aside, which
    /// do not change the content.
    #[must_use]
    pub fn set_asides(&self) -> &[Recorded<DocumentId>] {
        &self.set_asides
    }

    /// Every origin, in order.
    #[must_use]
    pub fn origins(&self) -> &[Recorded<Origin>] {
        &self.origins
    }

    /// The first origin, the one shown when one is asked for; `None` when
    /// there is none.
    #[must_use]
    pub fn primary_origin(&self) -> Option<&Recorded<Origin>> {
        self.origins.first()
    }

    /// The links in the set now, each in the order it last entered the set.
    #[must_use]
    pub fn links(&self) -> &[Uri] {
        &self.links
    }

    /// Entries of a kind this version does not know, kept whole.
    #[must_use]
    pub fn unknown(&self) -> &[Entry] {
        &self.unknown
    }

    /// Stored items that could not be read, kept as stored.
    #[must_use]
    pub fn unreadable(&self) -> &[Unreadable] {
        &self.unreadable
    }

    /// Facts that disagree: foreign entries first, in the total order of
    /// entries, then size disagreements in the order they were met.
    #[must_use]
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// The latest time among the entries of this document that the fold
    /// applied, an entry of an unknown kind included; `None` when there is
    /// none.
    ///
    /// A foreign entry is not counted, because it is not about this document,
    /// and neither is an unreadable item, because its time cannot be read. The
    /// time of an unreadable item can therefore be later than this one.
    #[must_use]
    pub fn last_at(&self) -> Option<&Timestamp> {
        self.last_at.as_ref()
    }

    /// The time for the next entry a writer writes about this document, given
    /// the clock's `now`: the later of `now` and one millisecond after
    /// [`Record::last_at`], so that the new entry follows every entry that was
    /// read (rule 10 of the model, `docnook::model`).
    ///
    /// # Errors
    ///
    /// [`TimeError::Exhausted`] when `last_at` is the largest time a
    /// [`Timestamp`] holds and so no later time exists.
    pub fn next_at(&self, now: Timestamp) -> Result<Timestamp, TimeError> {
        let Some(last) = &self.last_at else {
            return Ok(now);
        };
        if now > *last {
            return Ok(now);
        }
        last.unix_millis()
            .checked_add(1)
            .map(Timestamp::from_unix_millis)
            .ok_or_else(|| TimeError::Exhausted { last: last.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::value::{FetchedUrl, FileName, MediaType, UnknownKind};

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn actor(name: &str) -> Actor {
        Actor::new(name).expect("valid actor")
    }

    fn uri(text: &str) -> Uri {
        Uri::new(text).expect("valid uri")
    }

    fn reason(text: &str) -> Reason {
        Reason::new(text).expect("valid reason")
    }

    fn addition_with(size: u64, media: &str, name: Option<&str>) -> Addition {
        Addition::new(
            ByteSize::new(size),
            MediaType::new(media).expect("valid media type"),
            name.map(|n| FileName::new(n).expect("valid file name")),
        )
    }

    fn addition(size: u64) -> Addition {
        addition_with(size, "text/plain", None)
    }

    fn entry_in(document: u8, ms: i64, who: &str, kind: EntryKind) -> Entry {
        Entry::new(
            id(document),
            Timestamp::from_unix_millis(ms),
            actor(who),
            kind,
        )
        .expect("well formed")
    }

    fn entry(ms: i64, who: &str, kind: EntryKind) -> Entry {
        entry_in(1, ms, who, kind)
    }

    fn item(e: Entry) -> Decoded {
        Decoded::Entry(e)
    }

    fn fold(items: Vec<Decoded>) -> Record {
        Record::fold(id(1), items)
    }

    fn add(ms: i64, who: &str, size: u64) -> Decoded {
        item(entry(ms, who, EntryKind::Added(addition(size))))
    }

    fn remove(ms: i64, who: &str, why: &str) -> Decoded {
        item(entry(ms, who, EntryKind::Removed(reason(why))))
    }

    fn link_add(ms: i64, who: &str, text: &str) -> Decoded {
        item(entry(ms, who, EntryKind::LinkAdded(uri(text))))
    }

    fn link_remove(ms: i64, who: &str, text: &str) -> Decoded {
        item(entry(ms, who, EntryKind::LinkRemoved(uri(text))))
    }

    fn by_hand(ms: i64, who: &str) -> Decoded {
        item(entry(ms, who, EntryKind::Origin(Origin::ByHand)))
    }

    fn fetched(ms: i64, who: &str, url: &str) -> Decoded {
        item(entry(
            ms,
            who,
            EntryKind::Origin(Origin::Fetched {
                url: FetchedUrl::new(url).expect("valid url"),
                retrieved_at: Timestamp::from_unix_millis(ms),
            }),
        ))
    }

    fn unknown_entry(ms: i64, who: &str, kind: &str, payload: &[u8]) -> Entry {
        entry(
            ms,
            who,
            EntryKind::Unknown {
                kind: UnknownKind::new(kind).expect("valid kind"),
                payload: payload.to_vec(),
            },
        )
    }

    fn unreadable_item(raw: &[u8]) -> Decoded {
        Decoded::Unreadable(Unreadable::new(raw.to_vec(), UnreadableWhy::Undecodable))
    }

    fn link_strs(r: &Record) -> Vec<&str> {
        r.links().iter().map(Uri::as_str).collect()
    }

    fn stored_size(r: &Record) -> Option<u64> {
        match r.content() {
            Content::Stored(s) => Some(s.value().size().get()),
            _ => None,
        }
    }

    // ---- empty and completeness ----

    #[test]
    fn no_entries_is_absent_and_complete() {
        let r = fold(vec![]);
        assert_eq!(r.document(), &id(1));
        assert_eq!(r.content(), &Content::Absent);
        assert_eq!(r.completeness(), Completeness::Complete);
        assert!(r.additions().is_empty());
        assert!(r.removals().is_empty());
        assert!(r.origins().is_empty());
        assert!(r.links().is_empty());
        assert!(r.unknown().is_empty());
        assert!(r.unreadable().is_empty());
        assert!(r.conflicts().is_empty());
        assert_eq!(r.primary_origin(), None);
    }

    // ---- links ----

    #[test]
    fn link_add_remove_add_leaves_the_link() {
        let r = fold(vec![
            link_add(1, "a", "urn:x"),
            link_remove(2, "a", "urn:x"),
            link_add(3, "a", "urn:x"),
        ]);
        assert_eq!(link_strs(&r), ["urn:x"]);
    }

    #[test]
    fn removing_a_link_that_is_not_there_changes_nothing() {
        let r = fold(vec![
            link_add(1, "a", "urn:x"),
            link_remove(2, "a", "urn:y"),
        ]);
        assert_eq!(link_strs(&r), ["urn:x"]);
        let r = fold(vec![link_remove(1, "a", "urn:x")]);
        assert!(r.links().is_empty());
    }

    #[test]
    fn adding_a_link_that_is_there_keeps_its_position() {
        let r = fold(vec![
            link_add(1, "a", "urn:x"),
            link_add(2, "a", "urn:y"),
            link_add(3, "a", "urn:x"),
        ]);
        assert_eq!(link_strs(&r), ["urn:x", "urn:y"]);
    }

    #[test]
    fn a_link_added_after_its_removal_goes_to_the_end() {
        let r = fold(vec![
            link_add(1, "a", "urn:x"),
            link_add(2, "a", "urn:y"),
            link_remove(3, "a", "urn:x"),
            link_add(4, "a", "urn:x"),
        ]);
        assert_eq!(link_strs(&r), ["urn:y", "urn:x"]);
    }

    #[test]
    fn links_and_origins_before_the_add_are_recorded() {
        let r = fold(vec![
            link_add(1, "a", "urn:x"),
            by_hand(2, "a"),
            add(3, "a", 5),
        ]);
        assert_eq!(link_strs(&r), ["urn:x"]);
        assert_eq!(r.origins().len(), 1);
        assert_eq!(stored_size(&r), Some(5));

        let r = fold(vec![link_add(1, "a", "urn:x"), by_hand(2, "a")]);
        assert_eq!(r.content(), &Content::Absent);
        assert_eq!(link_strs(&r), ["urn:x"]);
        assert_eq!(r.origins().len(), 1);
    }

    #[test]
    fn a_link_is_the_same_only_by_its_exact_text() {
        let r = fold(vec![
            link_add(1, "a", "HTTP://h/"),
            link_remove(2, "a", "http://h/"),
        ]);
        assert_eq!(link_strs(&r), ["HTTP://h/"]);
        let r = fold(vec![
            link_add(1, "a", "http://h/%7Ea"),
            link_remove(2, "a", "http://h/~a"),
        ]);
        assert_eq!(link_strs(&r), ["http://h/%7Ea"]);
    }

    // ---- origins ----

    #[test]
    fn the_first_origin_is_the_primary_one() {
        let r = fold(vec![
            fetched(2, "a", "http://second/"),
            fetched(1, "a", "http://first/"),
        ]);
        assert_eq!(r.origins().len(), 2);
        let primary = r.primary_origin().expect("an origin");
        assert!(matches!(
            primary.value(),
            Origin::Fetched { url, .. } if url.as_str() == "http://first/"
        ));
        assert_eq!(primary.at(), &Timestamp::from_unix_millis(1));
        assert_eq!(primary.actor().as_str(), "a");
    }

    #[test]
    fn same_instant_and_actor_puts_fetched_before_by_hand() {
        let r = fold(vec![by_hand(1, "a"), fetched(1, "a", "http://h/")]);
        assert!(matches!(
            r.primary_origin().expect("an origin").value(),
            Origin::Fetched { .. }
        ));
        assert!(matches!(r.origins()[1].value(), Origin::ByHand));
    }

    // ---- content ----

    #[test]
    fn a_removal_with_nothing_added_has_no_previous_content() {
        let r = fold(vec![remove(1, "a", "gone")]);
        match r.content() {
            Content::Removed(removal) => {
                assert_eq!(removal.removal().value().as_str(), "gone");
                assert_eq!(removal.was(), None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_removal_after_an_add_keeps_what_was_there() {
        let r = fold(vec![add(1, "a", 10), remove(2, "b", "gone")]);
        match r.content() {
            Content::Removed(removal) => {
                assert_eq!(removal.removal().actor().as_str(), "b");
                let was = removal.was().expect("something was there");
                assert_eq!(was.value().size().get(), 10);
                assert_eq!(was.actor().as_str(), "a");
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn an_add_after_a_removal_is_a_new_fact() {
        let r = fold(vec![
            add(1, "a", 10),
            remove(2, "a", "gone"),
            add(3, "a", 10),
        ]);
        match r.content() {
            Content::Stored(s) => assert_eq!(s.at(), &Timestamp::from_unix_millis(3)),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_removal_after_a_removal_shows_the_first() {
        let r = fold(vec![
            add(1, "a", 10),
            remove(2, "a", "first"),
            remove(3, "a", "second"),
        ]);
        match r.content() {
            Content::Removed(removal) => {
                assert_eq!(removal.removal().value().as_str(), "first");
                assert!(removal.was().is_some());
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(r.removals().len(), 2);
    }

    #[test]
    fn an_add_after_an_add_does_not_change_the_content() {
        let r = fold(vec![add(1, "a", 10), add(2, "a", 10)]);
        match r.content() {
            Content::Stored(s) => assert_eq!(s.at(), &Timestamp::from_unix_millis(1)),
            other => panic!("unexpected {other:?}"),
        }
    }

    // ---- set-asides: one test for each row of the fold's table ----

    fn set_aside(ms: i64, who: &str, actual: u8) -> Decoded {
        item(entry(ms, who, EntryKind::SetAside { actual: id(actual) }))
    }

    fn set_aside_note(r: &Record) -> &SetAsideNote {
        match r.content() {
            Content::SetAside(note) => note,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn set_aside_ids(r: &Record) -> Vec<DocumentId> {
        r.set_asides()
            .iter()
            .map(|set_aside| set_aside.value().clone())
            .collect()
    }

    #[test]
    fn a_set_aside_with_nothing_added_has_no_previous_content() {
        let r = fold(vec![set_aside(1, "a", 9)]);
        let note = set_aside_note(&r);
        assert_eq!(note.set_aside().value(), &id(9));
        assert_eq!(note.set_aside().at(), &at(1));
        assert_eq!(note.set_aside().actor().as_str(), "a");
        assert_eq!(note.was(), None);
        assert_eq!(set_aside_ids(&r), [id(9)]);
    }

    #[test]
    fn a_set_aside_after_an_add_keeps_what_was_stored() {
        let r = fold(vec![add(1, "a", 10), set_aside(2, "b", 9)]);
        let note = set_aside_note(&r);
        assert_eq!(note.set_aside().actor().as_str(), "b");
        let was = note.was().expect("something was stored");
        assert_eq!(was.value().size().get(), 10);
        assert_eq!(was.at(), &at(1));
    }

    #[test]
    fn a_set_aside_after_a_removal_changes_nothing_but_the_list_of_set_asides() {
        let r = fold(vec![
            add(1, "a", 10),
            remove(2, "a", "gone"),
            set_aside(3, "a", 9),
        ]);
        match r.content() {
            Content::Removed(removal) => {
                assert_eq!(removal.removal().value().as_str(), "gone");
                assert!(removal.was().is_some());
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(set_aside_ids(&r), [id(9)]);

        let r = fold(vec![remove(1, "a", "gone"), set_aside(2, "a", 9)]);
        assert!(matches!(r.content(), Content::Removed(_)));
        assert_eq!(r.set_asides().len(), 1);
    }

    #[test]
    fn a_set_aside_after_a_set_aside_keeps_showing_the_first() {
        let r = fold(vec![
            add(1, "a", 10),
            set_aside(2, "a", 8),
            set_aside(3, "b", 9),
        ]);
        let note = set_aside_note(&r);
        assert_eq!(note.set_aside().value(), &id(8));
        assert_eq!(note.set_aside().at(), &at(2));
        assert_eq!(note.was().expect("stored").value().size().get(), 10);
        assert_eq!(set_aside_ids(&r), [id(8), id(9)]);
    }

    #[test]
    fn an_add_after_a_set_aside_is_stored_again() {
        let r = fold(vec![add(1, "a", 10), set_aside(2, "a", 9), add(3, "b", 10)]);
        match r.content() {
            Content::Stored(s) => {
                assert_eq!(s.at(), &at(3));
                assert_eq!(s.actor().as_str(), "b");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(r.additions().len(), 2);
        assert_eq!(set_aside_ids(&r), [id(9)]);

        let r = fold(vec![set_aside(1, "a", 9), add(2, "a", 10)]);
        assert_eq!(stored_size(&r), Some(10));
    }

    #[test]
    fn a_removal_after_a_set_aside_is_removed_with_what_was_stored_before_it() {
        let r = fold(vec![
            add(1, "a", 10),
            set_aside(2, "a", 9),
            remove(3, "b", "gone"),
        ]);
        match r.content() {
            Content::Removed(removal) => {
                assert_eq!(removal.removal().actor().as_str(), "b");
                let was = removal.was().expect("something was stored");
                assert_eq!(was.value().size().get(), 10);
                assert_eq!(was.at(), &at(1));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(set_aside_ids(&r), [id(9)]);
    }

    #[test]
    fn a_removal_after_a_set_aside_of_nothing_has_no_previous_content() {
        let r = fold(vec![set_aside(1, "a", 9), remove(2, "a", "gone")]);
        match r.content() {
            Content::Removed(removal) => assert_eq!(removal.was(), None),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_set_aside_is_not_a_partial_record_and_is_not_a_conflict() {
        let r = fold(vec![add(1, "a", 10), set_aside(2, "a", 9)]);
        assert_eq!(r.completeness(), Completeness::Complete);
        assert!(r.conflicts().is_empty());
        assert!(r.unknown().is_empty());
    }

    #[test]
    fn a_set_aside_counts_in_last_at_and_next_at() {
        let r = fold(vec![add(10, "a", 1), set_aside(40, "a", 9)]);
        assert_eq!(r.last_at(), Some(&at(40)));
        assert_eq!(r.next_at(at(20)), Ok(at(41)));
    }

    #[test]
    fn at_the_same_instant_and_actor_a_set_aside_comes_after_a_removal_and_before_an_unknown_kind()
    {
        // One actor, one millisecond: the order of the kinds decides. A
        // removal first, then the set-aside, which changes nothing.
        let r = fold(vec![set_aside(1, "a", 9), remove(1, "a", "gone")]);
        assert!(matches!(r.content(), Content::Removed(_)));
        // The add comes first, so the set-aside takes effect on it.
        let r = fold(vec![set_aside(1, "a", 9), add(1, "a", 3)]);
        assert!(matches!(r.content(), Content::SetAside(_)));
        assert!(set_aside_note(&r).was().is_some());
        // An unknown entry of the same time and actor sorts after it.
        let future = unknown_entry(1, "a", "future", &[1]);
        let set = entry(1, "a", EntryKind::SetAside { actual: id(9) });
        assert!(set < future);
    }

    // ---- additions and removals ----

    #[test]
    fn every_add_is_kept_even_with_other_details() {
        let first = item(entry(
            1,
            "a",
            EntryKind::Added(addition_with(10, "text/plain", Some("a.txt"))),
        ));
        let second = item(entry(
            2,
            "a",
            EntryKind::Added(addition_with(10, "text/markdown", None)),
        ));
        let r = fold(vec![first, second]);
        assert_eq!(r.additions().len(), 2);
        assert_eq!(r.additions()[0].value().media_type().as_str(), "text/plain");
        assert_eq!(
            r.additions()[1].value().media_type().as_str(),
            "text/markdown"
        );
        assert!(r.conflicts().is_empty());
    }

    #[test]
    fn every_removal_is_kept_including_before_a_later_add() {
        let r = fold(vec![remove(1, "a", "one"), remove(2, "a", "two")]);
        assert_eq!(r.removals().len(), 2);
        let r = fold(vec![remove(1, "a", "one"), add(2, "a", 1)]);
        assert_eq!(r.removals().len(), 1);
        assert_eq!(r.removals()[0].value().as_str(), "one");
        assert_eq!(stored_size(&r), Some(1));
    }

    #[test]
    fn adds_that_differ_only_in_media_type_case_are_one_addition() {
        let upper = item(entry(
            1,
            "a",
            EntryKind::Added(addition_with(10, "Text/Plain", None)),
        ));
        let lower = item(entry(
            1,
            "a",
            EntryKind::Added(addition_with(10, "text/plain", None)),
        ));
        let r = fold(vec![upper, lower]);
        assert_eq!(r.additions().len(), 1);
    }

    // ---- size ----

    #[test]
    fn a_second_add_with_another_size_is_a_conflict() {
        let r = fold(vec![add(1, "a", 10), add(2, "a", 20)]);
        assert_eq!(r.conflicts().len(), 1);
        match &r.conflicts()[0] {
            Conflict::SizeDisagrees { first, entry } => {
                assert_eq!(first.get(), 10);
                assert_eq!(entry.at(), &Timestamp::from_unix_millis(2));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(stored_size(&r), Some(10));
        assert_eq!(r.additions().len(), 2);
    }

    #[test]
    fn size_is_compared_with_the_first_add_across_a_removal() {
        let r = fold(vec![
            add(1, "a", 10),
            remove(2, "a", "gone"),
            add(3, "a", 20),
        ]);
        assert_eq!(r.conflicts().len(), 1);
        assert!(matches!(
            &r.conflicts()[0],
            Conflict::SizeDisagrees { first, .. } if first.get() == 10
        ));
        assert_eq!(stored_size(&r), Some(20));
    }

    #[test]
    fn the_same_size_is_not_a_conflict() {
        let r = fold(vec![add(1, "a", 10), add(2, "a", 10), add(3, "b", 10)]);
        assert!(r.conflicts().is_empty());
    }

    // ---- foreign entries ----

    #[test]
    fn an_entry_of_another_document_is_foreign_and_not_applied() {
        let other = entry_in(2, 1, "a", EntryKind::Added(addition(99)));
        let r = fold(vec![item(other.clone()), add(2, "a", 5)]);
        assert_eq!(r.conflicts(), &[Conflict::Foreign(other)]);
        assert_eq!(stored_size(&r), Some(5));
        assert_eq!(r.additions().len(), 1);
    }

    #[test]
    fn conflicts_list_foreign_first_then_size_disagreements() {
        let foreign_late = entry_in(0, 50, "a", EntryKind::Added(addition(1)));
        let foreign_early = entry_in(0, 5, "a", EntryKind::Added(addition(1)));
        let r = fold(vec![
            add(1, "a", 10),
            add(2, "a", 20),
            item(foreign_late.clone()),
            item(foreign_early.clone()),
        ]);
        assert_eq!(r.conflicts().len(), 3);
        assert_eq!(r.conflicts()[0], Conflict::Foreign(foreign_early));
        assert_eq!(r.conflicts()[1], Conflict::Foreign(foreign_late));
        assert!(matches!(r.conflicts()[2], Conflict::SizeDisagrees { .. }));
    }

    // ---- the same instant ----

    #[test]
    fn link_added_and_removed_at_the_same_instant_by_one_actor_is_not_there() {
        let r = fold(vec![
            link_add(1, "a", "urn:x"),
            link_remove(1, "a", "urn:x"),
        ]);
        assert!(r.links().is_empty());
    }

    #[test]
    fn added_and_removed_at_the_same_instant_by_one_actor_is_removed() {
        let r = fold(vec![add(1, "a", 3), remove(1, "a", "gone")]);
        match r.content() {
            Content::Removed(removal) => assert!(removal.was().is_some()),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn at_the_same_instant_the_actor_name_decides() {
        let r = fold(vec![remove(1, "a", "gone"), add(1, "b", 3)]);
        assert!(matches!(r.content(), Content::Stored(_)));
        let r = fold(vec![remove(1, "b", "gone"), add(1, "a", 3)]);
        assert!(matches!(r.content(), Content::Removed(_)));
    }

    #[test]
    fn equal_entries_count_once() {
        let r = fold(vec![add(1, "a", 3), add(1, "a", 3), add(1, "a", 3)]);
        assert_eq!(r.additions().len(), 1);
        let r = fold(vec![remove(1, "a", "gone"), remove(1, "a", "gone")]);
        assert_eq!(r.removals().len(), 1);
    }

    // ---- unknown and unreadable ----

    #[test]
    fn an_unknown_entry_is_kept_whole_and_makes_the_record_partial() {
        let e = unknown_entry(1, "a", "future", &[1, 2, 3]);
        let r = fold(vec![item(e.clone()), add(2, "a", 5)]);
        assert_eq!(r.unknown(), &[e]);
        assert_eq!(r.completeness(), Completeness::Partial);
        assert_eq!(stored_size(&r), Some(5));
    }

    #[test]
    fn unknown_entries_that_differ_in_payload_bytes_are_two() {
        let a = unknown_entry(1, "a", "future", b"{\"a\":1}");
        let b = unknown_entry(1, "a", "future", b"{ \"a\": 1 }");
        let r = fold(vec![item(a.clone()), item(b.clone()), item(a)]);
        assert_eq!(r.unknown().len(), 2);
    }

    #[test]
    fn an_unreadable_item_is_kept_with_its_bytes_and_makes_the_record_partial() {
        let r = fold(vec![unreadable_item(b"\xff\x00garbage"), add(1, "a", 5)]);
        assert_eq!(r.unreadable().len(), 1);
        assert_eq!(r.unreadable()[0].raw(), b"\xff\x00garbage");
        assert_eq!(r.unreadable()[0].why(), &UnreadableWhy::Undecodable);
        assert_eq!(r.completeness(), Completeness::Partial);
        assert_eq!(stored_size(&r), Some(5));
    }

    #[test]
    fn equal_unreadable_items_count_once_and_differing_ones_do_not() {
        let r = fold(vec![
            unreadable_item(b"x"),
            unreadable_item(b"x"),
            unreadable_item(b"y"),
        ]);
        assert_eq!(r.unreadable().len(), 2);
        // The same bytes with another reason are another item.
        let other = Decoded::Unreadable(Unreadable::new(
            b"x".to_vec(),
            UnreadableWhy::Entry(EntryError::DerivedFromSelf),
        ));
        let r = fold(vec![unreadable_item(b"x"), other]);
        assert_eq!(r.unreadable().len(), 2);
    }

    #[test]
    fn every_unreadable_reason_can_be_made() {
        let reasons = [
            UnreadableWhy::Undecodable,
            UnreadableWhy::Id(IdError::WrongLength { found: 1 }),
            UnreadableWhy::Value(ValueError::Empty {
                what: crate::domain::error::ValueName::Actor,
            }),
            UnreadableWhy::Entry(EntryError::DerivedFromSelf),
        ];
        let items: Vec<Decoded> = reasons
            .iter()
            .map(|why| Decoded::Unreadable(Unreadable::new(b"x".to_vec(), why.clone())))
            .collect();
        let r = fold(items);
        assert_eq!(r.unreadable().len(), 4);
    }

    #[test]
    fn a_complete_record_has_no_unknown_and_no_unreadable_items() {
        let r = fold(vec![
            add(1, "a", 1),
            by_hand(1, "a"),
            link_add(1, "a", "urn:x"),
        ]);
        assert_eq!(r.completeness(), Completeness::Complete);
    }

    // ---- the time of the next entry ----

    fn at(ms: i64) -> Timestamp {
        Timestamp::from_unix_millis(ms)
    }

    #[test]
    fn next_at_without_entries_is_now() {
        let r = fold(vec![]);
        assert_eq!(r.last_at(), None);
        assert_eq!(r.next_at(at(-5)), Ok(at(-5)));
        assert_eq!(r.next_at(at(7)), Ok(at(7)));
    }

    #[test]
    fn next_at_keeps_a_now_after_the_last_entry() {
        let r = fold(vec![add(10, "a", 1), by_hand(12, "a")]);
        assert_eq!(r.last_at(), Some(&at(12)));
        assert_eq!(r.next_at(at(13)), Ok(at(13)));
        assert_eq!(r.next_at(at(500)), Ok(at(500)));
    }

    #[test]
    fn next_at_puts_a_now_at_or_before_the_last_entry_one_millisecond_after_it() {
        let r = fold(vec![add(10, "a", 1), by_hand(12, "a")]);
        assert_eq!(r.next_at(at(12)), Ok(at(13)));
        assert_eq!(r.next_at(at(3)), Ok(at(13)));
        assert_eq!(r.next_at(at(i64::MIN)), Ok(at(13)));
    }

    #[test]
    fn next_at_counts_the_time_of_an_unknown_entry() {
        let r = fold(vec![
            add(10, "a", 1),
            item(unknown_entry(40, "a", "future", &[1])),
        ]);
        assert_eq!(r.last_at(), Some(&at(40)));
        assert_eq!(r.next_at(at(20)), Ok(at(41)));
    }

    #[test]
    fn next_at_does_not_count_the_time_of_a_foreign_entry() {
        let r = fold(vec![
            add(10, "a", 1),
            item(entry_in(2, 90, "a", EntryKind::Added(addition(1)))),
        ]);
        assert_eq!(r.last_at(), Some(&at(10)));
        assert_eq!(r.next_at(at(20)), Ok(at(20)));
    }

    #[test]
    fn next_at_does_not_count_an_unreadable_item() {
        let r = fold(vec![unreadable_item(b"junk")]);
        assert_eq!(r.last_at(), None);
        assert_eq!(r.next_at(at(20)), Ok(at(20)));
    }

    #[test]
    fn next_at_is_exhausted_after_the_largest_time() {
        let r = fold(vec![add(i64::MAX, "a", 1)]);
        assert_eq!(
            r.next_at(at(i64::MAX)),
            Err(TimeError::Exhausted { last: at(i64::MAX) })
        );
        assert_eq!(
            r.next_at(at(0)),
            Err(TimeError::Exhausted { last: at(i64::MAX) })
        );
    }

    // ---- order and repetition do not matter ----

    /// Six distinct items: an add, a second add of another size, a link add, a
    /// foreign entry, an unknown-kind entry and an unreadable item.
    fn mixed_items() -> Vec<Decoded> {
        vec![
            add(1, "a", 10),
            add(2, "a", 20),
            link_add(3, "a", "urn:x"),
            item(entry_in(2, 3, "a", EntryKind::Added(addition(1)))),
            item(unknown_entry(5, "a", "future", &[7])),
            unreadable_item(b"junk"),
        ]
    }

    fn permute(items: &mut [Decoded], k: usize, results: &mut Vec<Record>) {
        if k == items.len() {
            results.push(fold(items.to_vec()));
            return;
        }
        for i in k..items.len() {
            items.swap(k, i);
            permute(items, k + 1, results);
            items.swap(k, i);
        }
    }

    #[test]
    fn every_order_of_a_small_set_gives_the_same_record() {
        let mut items = mixed_items();
        // A duplicated item joins the set.
        items.push(items[0].clone());
        // 7 items, 5040 orders; the duplicate makes the set differ from the six
        // only by repetition, so the result must equal the one without it.
        let expected = fold(items[..6].to_vec());
        assert_eq!(expected.completeness(), Completeness::Partial);
        assert_eq!(stored_size(&expected), Some(10));
        assert_eq!(expected.additions().len(), 2);
        assert!(expected.removals().is_empty());
        assert_eq!(link_strs(&expected), ["urn:x"]);
        assert_eq!(expected.unknown().len(), 1);
        assert_eq!(expected.unreadable().len(), 1);
        assert_eq!(expected.conflicts().len(), 2);
        assert!(matches!(expected.conflicts()[0], Conflict::Foreign(_)));
        assert!(matches!(
            &expected.conflicts()[1],
            Conflict::SizeDisagrees { first, entry }
                if first.get() == 10 && matches!(entry.kind(), EntryKind::Added(a) if a.size().get() == 20)
        ));
        let mut results = Vec::new();
        permute(&mut items, 0, &mut results);
        assert_eq!(results.len(), 5040);
        assert!(results.iter().all(|r| *r == expected));
    }

    struct XorShift(u64);

    impl XorShift {
        fn step(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    #[test]
    fn shuffled_larger_sets_with_repeats_give_the_same_record() {
        let mut items = Vec::new();
        for n in 0..40_i64 {
            items.push(add(n, "a", 10 + u64::from(n.unsigned_abs() % 3 == 0) * 5));
            items.push(link_add(n, "b", &format!("urn:l{}", n % 5)));
            items.push(link_remove(n + 1, "c", &format!("urn:l{}", (n + 2) % 5)));
            if n % 7 == 0 {
                items.push(remove(n, "d", "gone"));
                items.push(item(entry_in(2, n, "f", EntryKind::Added(addition(1)))));
            }
            if n % 11 == 0 {
                items.push(unreadable_item(&[u8::try_from(n).unwrap_or(0)]));
                items.push(item(unknown_entry(n, "e", "future", &[1])));
            }
        }
        let expected = fold(items.clone());
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..50 {
            let mut shuffled = items.clone();
            // Fisher-Yates.
            for i in (1..shuffled.len()).rev() {
                let j = usize::try_from(rng.step() % (i as u64 + 1)).expect("fits");
                shuffled.swap(i, j);
            }
            // Repeat some items.
            for _ in 0..10 {
                let k = usize::try_from(rng.step() % shuffled.len() as u64).expect("fits");
                shuffled.push(shuffled[k].clone());
            }
            assert_eq!(fold(shuffled), expected);
        }
    }
}
