//! An entry: one immutable, timestamped statement about one document.

use super::error::EntryError;
use super::id::DocumentId;
use super::value::{
    Actor, ByteSize, FetchedUrl, FileName, MediaType, Reason, Timestamp, Tool, UnknownKind, Uri,
};

/// What one add stated about the bytes: their size, media type and, when the
/// adder knew it, the file name.
///
/// This is the one definition of the fact an add records. Its parts are
/// already checked values, so building one cannot fail.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Addition {
    size: ByteSize,
    media_type: MediaType,
    file_name: Option<FileName>,
}

impl Addition {
    /// Gathers the three parts of the fact.
    #[must_use]
    pub fn new(size: ByteSize, media_type: MediaType, file_name: Option<FileName>) -> Self {
        Self {
            size,
            media_type,
            file_name,
        }
    }

    /// The size of the bytes.
    #[must_use]
    pub fn size(&self) -> &ByteSize {
        &self.size
    }

    /// The media type of the bytes.
    #[must_use]
    pub fn media_type(&self) -> &MediaType {
        &self.media_type
    }

    /// The file name the bytes had, if one was given.
    #[must_use]
    pub fn file_name(&self) -> Option<&FileName> {
        self.file_name.as_ref()
    }
}

/// Where a document came from.
///
/// The order of the variants is part of the total order of entries: variants
/// are never reordered.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// Fetched from a URL, which is kept as it was given, at a recorded time.
    Fetched {
        /// Where the bytes were fetched from.
        url: FetchedUrl,
        /// When they were fetched.
        retrieved_at: Timestamp,
    },
    /// Made from another document by a tool.
    Derived {
        /// The document this one was made from; never the entry's own
        /// document.
        from: DocumentId,
        /// The tool and version that made it.
        tool: Tool,
    },
    /// Added by hand, with nothing further to say.
    ByHand,
}

/// The kind of an entry, with what that kind states.
///
/// The order of the variants is a rule, not a layout: it settles which of two
/// entries comes first when their document, time and actor are all equal, and
/// so what a record says. Variants are never reordered; a new kind is added
/// just before [`EntryKind::Unknown`]. The rule is written out in the
/// "Invariants" section of the [`domain`](super) module doc.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryKind {
    /// The bytes were added.
    Added(Addition),
    /// The document has an origin.
    Origin(Origin),
    /// A link was attached.
    LinkAdded(Uri),
    /// A link was taken off. It takes off only a link with the same text.
    LinkRemoved(Uri),
    /// The bytes were removed, for the reason given.
    Removed(Reason),
    /// In this location, bytes that did not match the name they were stored
    /// under were set aside: moved, whole, to where the name does not reach.
    /// `actual` is the id those bytes hash to.
    ///
    /// The statement is about the location the entry is kept in (rule 8 of the
    /// model), and it is written only by a verify that moved the bytes
    /// (rule 12).
    SetAside {
        /// The id the set-aside bytes hash to.
        actual: DocumentId,
    },
    /// A kind this version does not know, kept whole so that it is passed on.
    ///
    /// The payload is opaque: it is compared as bytes and never read.
    Unknown {
        /// The kind name as stored.
        kind: UnknownKind,
        /// The payload exactly as stored.
        payload: Vec<u8>,
    },
}

/// One immutable statement about a document: which document, when, who said
/// it, and what.
///
/// Entries are totally ordered by (document, time, actor, kind), which is how
/// a record decides what came first; equal entries are one entry. A change to
/// a document is a new entry, never an edit.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Entry {
    document: DocumentId,
    at: Timestamp,
    actor: Actor,
    kind: EntryKind,
}

impl Entry {
    /// Makes an entry, refusing one that contradicts itself.
    ///
    /// # Errors
    ///
    /// [`EntryError::DerivedFromSelf`] when `kind` is a derived origin whose
    /// source is `document`.
    pub fn new(
        document: DocumentId,
        at: Timestamp,
        actor: Actor,
        kind: EntryKind,
    ) -> Result<Self, EntryError> {
        if let EntryKind::Origin(Origin::Derived { from, .. }) = &kind
            && *from == document
        {
            return Err(EntryError::DerivedFromSelf);
        }
        Ok(Self {
            document,
            at,
            actor,
            kind,
        })
    }

    /// The document the entry is about.
    #[must_use]
    pub fn document(&self) -> &DocumentId {
        &self.document
    }

    /// When the writer's clock said the entry was written.
    #[must_use]
    pub fn at(&self) -> &Timestamp {
        &self.at
    }

    /// Who wrote the entry.
    #[must_use]
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// What the entry states.
    #[must_use]
    pub fn kind(&self) -> &EntryKind {
        &self.kind
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn actor(name: &str) -> Actor {
        Actor::new(name).expect("valid actor")
    }

    fn at(ms: i64) -> Timestamp {
        Timestamp::from_unix_millis(ms)
    }

    fn uri(text: &str) -> Uri {
        Uri::new(text).expect("valid uri")
    }

    fn added() -> EntryKind {
        EntryKind::Added(Addition::new(
            ByteSize::new(1),
            MediaType::new("text/plain").expect("valid"),
            None,
        ))
    }

    fn entry(document: u8, ms: i64, who: &str, kind: EntryKind) -> Entry {
        Entry::new(id(document), at(ms), actor(who), kind).expect("well formed")
    }

    #[test]
    fn derived_from_itself_is_refused() {
        let kind = EntryKind::Origin(Origin::Derived {
            from: id(1),
            tool: Tool::new("t", "1").expect("valid"),
        });
        assert_eq!(
            Entry::new(id(1), at(0), actor("a"), kind.clone()),
            Err(EntryError::DerivedFromSelf)
        );
        let other = Entry::new(id(2), at(0), actor("a"), kind).expect("another source");
        assert_eq!(other.document(), &id(2));
        assert_eq!(other.actor().as_str(), "a");
        assert_eq!(other.at(), &at(0));
        assert!(matches!(
            other.kind(),
            EntryKind::Origin(Origin::Derived { .. })
        ));
    }

    #[test]
    fn addition_exposes_its_parts() {
        let name = FileName::new("a.txt").expect("valid");
        let a = Addition::new(
            ByteSize::new(7),
            MediaType::new("text/plain").expect("valid"),
            Some(name.clone()),
        );
        assert_eq!(a.size().get(), 7);
        assert_eq!(a.media_type().as_str(), "text/plain");
        assert_eq!(a.file_name(), Some(&name));
    }

    #[test]
    fn entries_order_by_document_then_time_then_actor_then_kind() {
        let base = entry(2, 5, "b", added());
        // Each earlier field outweighs every later one.
        assert!(
            entry(
                1,
                9,
                "z",
                EntryKind::Removed(Reason::new("r").expect("valid"))
            ) < base
        );
        assert!(
            entry(
                2,
                4,
                "z",
                EntryKind::Removed(Reason::new("r").expect("valid"))
            ) < base
        );
        assert!(
            entry(
                2,
                5,
                "a",
                EntryKind::Removed(Reason::new("r").expect("valid"))
            ) < base
        );
        // Only when the first three are equal does the kind decide.
        assert!(
            base < entry(
                2,
                5,
                "b",
                EntryKind::Removed(Reason::new("r").expect("valid"))
            )
        );
        // The actor compares as a plain string.
        assert!(entry(1, 1, "B", added()) < entry(1, 1, "a", added()));
    }

    #[test]
    fn kinds_order_by_declaration() {
        let kinds = [
            added(),
            EntryKind::Origin(Origin::ByHand),
            EntryKind::LinkAdded(uri("a:x")),
            EntryKind::LinkRemoved(uri("a:x")),
            EntryKind::Removed(Reason::new("r").expect("valid")),
            EntryKind::SetAside { actual: id(2) },
            EntryKind::Unknown {
                kind: UnknownKind::new("k").expect("valid"),
                payload: Vec::new(),
            },
        ];
        for pair in kinds.windows(2) {
            assert!(pair[0] < pair[1], "{:?} < {:?}", pair[0], pair[1]);
        }
    }

    #[test]
    fn origins_order_fetched_derived_by_hand() {
        let fetched = Origin::Fetched {
            url: FetchedUrl::new("http://h/").expect("valid"),
            retrieved_at: at(0),
        };
        let derived = Origin::Derived {
            from: id(1),
            tool: Tool::new("t", "1").expect("valid"),
        };
        assert!(fetched < derived);
        assert!(derived < Origin::ByHand);
    }
}
