//! What a check of the bytes under a name finds, judged against what the record
//! says. The tables are in the [`domain`](super) module doc.
//!
//! Two observations of the bytes under an id exist: reading them (and hashing
//! what was read) and asking only their size. Each is turned into a finding by
//! one function, [`ReadFinding::judge`] and [`SizeFinding::judge`], and those
//! are the only places that put an observation and a record's [`Content`]
//! together. The two share the rows that do not depend on how the bytes were
//! observed, and [`Expectation`] holds them in one place: whether the record
//! says there should be bytes ([`Expectation::of`], the only match on
//! [`Content`] for that question), what an absence means
//! ([`Expectation::absence`]) and what bytes the record did not expect mean
//! ([`Expectation::when_found`]).
//!
//! Nothing here reads, hashes or counts bytes: the contents of an observation
//! (`I` for the bytes that were read, `C` for what a caller must keep to act on
//! a corrupt one) are carried without being looked at, so this module does not
//! depend on how the outside world holds bytes.
//!
//! Which ids are read and which are only sized is decided by [`Level::check`].

use std::num::NonZeroU64;

use thiserror::Error;

use super::entry::Addition;
use super::id::DocumentId;
use super::record::{Content, Recorded, Removal};
use super::value::ByteSize;

/// What reading the bytes under an id found. Only the code that reads them
/// makes one.
///
/// `I` is what the intact bytes are (kept to be handed on) and `C` what is
/// kept of corrupt bytes (so that they can be named later). The domain does not
/// look into either.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Inspected<I, C> {
    /// Bytes are stored and they hash to the id.
    Intact(I),
    /// Bytes are stored and they do not hash to the id.
    Corrupt {
        /// The id the stored bytes hash to.
        actual: DocumentId,
        /// What the reader keeps of them.
        held: C,
    },
    /// No bytes are stored under the id.
    Missing,
}

/// What asking only for the size of the bytes under an id found.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Measured {
    /// Bytes are stored, and they are this long.
    Size(ByteSize),
    /// No bytes are stored under the id.
    Missing,
}

/// What a record says about the bytes under its document's id: that they are
/// there, or that nothing says they should be.
///
/// [`Expectation::of`] is the only place that looks at a [`Content`] to decide
/// this. A [`Content`] that is not `Stored` (no add, a removal, or bytes set
/// aside) is `NotExpected` and is kept whole, so what a finding says about it
/// is computed from it and nowhere else.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Expectation {
    /// The record says the bytes are stored, as this add stated.
    Stored(Recorded<Addition>),
    /// The record does not say the bytes are stored. The content is why.
    ///
    /// [`Expectation::of`] never puts a `Stored` content here.
    NotExpected(Content),
}

impl Expectation {
    /// What `content` says about the bytes.
    #[must_use]
    pub fn of(content: &Content) -> Self {
        match content {
            Content::Stored(addition) => Self::Stored(addition.clone()),
            Content::Absent | Content::Removed(_) | Content::SetAside(_) => {
                Self::NotExpected(content.clone())
            }
        }
    }

    /// What it means that there are no bytes, whichever way that was observed:
    /// [`Absence::Missing`] when the record says they should be there,
    /// [`Absence::NotStored`] when it does not.
    #[must_use]
    pub fn absence(self) -> Absence {
        match self {
            Self::Stored(addition) => Absence::Missing(addition),
            Self::NotExpected(content) => Absence::NotStored(content),
        }
    }

    /// What it means that there are bytes, before anything about the bytes
    /// themselves is looked at: [`Presence::Expected`] with the add the record
    /// states when it expects them, and the [`Unexpected`] it makes of them
    /// when it does not: [`Unexpected::UnfinishedRemoval`] for a removal and
    /// [`Unexpected::Unrecorded`] for no add, or bytes set aside. A
    /// `NotExpected` made by hand around a stored content, which
    /// [`Expectation::of`] never makes, is read as `Unrecorded`.
    #[must_use]
    pub fn when_found(self) -> Presence {
        match self {
            Self::Stored(addition) => Presence::Expected(addition),
            Self::NotExpected(Content::Removed(removal)) => {
                Presence::Unexpected(Unexpected::UnfinishedRemoval(removal))
            }
            Self::NotExpected(Content::Absent | Content::SetAside(_) | Content::Stored(_)) => {
                Presence::Unexpected(Unexpected::Unrecorded)
            }
        }
    }
}

/// What it means that there are bytes under the id, as far as the record goes;
/// [`Expectation::when_found`] makes it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Presence {
    /// The record says the bytes are stored, as this add stated. What the
    /// bytes are is for the observation to say.
    Expected(Recorded<Addition>),
    /// The record does not say the bytes are stored.
    Unexpected(Unexpected),
}

/// What it means that there are no bytes under the id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Absence {
    /// The record says the bytes are stored, as this add stated, and they are
    /// not there.
    Missing(Recorded<Addition>),
    /// The record does not say the bytes are stored, so there is nothing
    /// missing. The content is what it says.
    NotStored(Content),
}

/// What it means that there are bytes the record does not say are stored.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Unexpected {
    /// The record says the bytes were removed, and they are still there: a
    /// removal that was recorded and not finished.
    UnfinishedRemoval(Removal),
    /// The record has no add that is in force: none was seen, or the bytes
    /// were set aside after it. An add in progress, a failed add, or an add
    /// that came after bytes were set aside all look like this.
    Unrecorded,
}

/// What corrupt bytes are, with what the record said at the time.
///
/// Only [`ReadFinding::judge`] makes one. Nothing about the record is dropped:
/// [`Corruption::was`] is the whole content, so a caller can tell a document
/// that the record says is stored from one it does not.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Corruption<C> {
    actual: DocumentId,
    was: Content,
    held: C,
}

impl<C> Corruption<C> {
    /// The id the stored bytes hash to.
    #[must_use]
    pub fn actual(&self) -> &DocumentId {
        &self.actual
    }

    /// What the record said about the bytes when they were found corrupt.
    #[must_use]
    pub fn was(&self) -> &Content {
        &self.was
    }

    /// What the reader kept of the bytes.
    #[must_use]
    pub fn held(&self) -> &C {
        &self.held
    }

    /// What the record said, as an [`Expectation`]: the question of whether it
    /// said the bytes should be there, answered where it is answered.
    #[must_use]
    pub fn expectation(&self) -> Expectation {
        Expectation::of(&self.was)
    }

    /// The same finding without what the reader kept.
    #[must_use]
    pub fn forget(self) -> Corruption<()> {
        self.split().0
    }

    /// The finding without what the reader kept, and what the reader kept.
    #[must_use]
    pub fn split(self) -> (Corruption<()>, C) {
        (
            Corruption {
                actual: self.actual,
                was: self.was,
                held: (),
            },
            self.held,
        )
    }
}

/// What a read of the bytes under an id, judged against the record, found.
///
/// Every observation and every content gives exactly one of these, by
/// [`ReadFinding::judge`]. The table of rows is in the [`domain`](super)
/// module doc.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReadFinding<I, C> {
    /// The record says the bytes are stored, and they are intact.
    Healthy(I),
    /// The bytes are intact and the record does not say they are stored.
    Unexpected(Unexpected, I),
    /// The bytes do not hash to the id, whatever the record says.
    Corrupt(Corruption<C>),
    /// There are no bytes.
    Absent(Absence),
}

impl<I, C> ReadFinding<I, C> {
    /// Judges what was `inspected` against the `content` of the record.
    #[must_use]
    pub fn judge(inspected: Inspected<I, C>, content: &Content) -> Self {
        match inspected {
            Inspected::Missing => Self::Absent(Expectation::of(content).absence()),
            Inspected::Corrupt { actual, held } => Self::Corrupt(Corruption {
                actual,
                was: content.clone(),
                held,
            }),
            Inspected::Intact(intact) => match Expectation::of(content).when_found() {
                Presence::Expected(_) => Self::Healthy(intact),
                Presence::Unexpected(unexpected) => Self::Unexpected(unexpected, intact),
            },
        }
    }

    /// The same finding without the bytes and without what was kept of them.
    #[must_use]
    pub fn forget(self) -> ReadFinding<(), ()> {
        match self {
            Self::Healthy(_) => ReadFinding::Healthy(()),
            Self::Unexpected(unexpected, _) => ReadFinding::Unexpected(unexpected, ()),
            Self::Corrupt(corruption) => ReadFinding::Corrupt(corruption.forget()),
            Self::Absent(absence) => ReadFinding::Absent(absence),
        }
    }
}

/// What asking the size of the bytes under an id, judged against the record,
/// found. [`SizeFinding::judge`] makes it.
///
/// A size cannot show corruption, so there is no corrupt variant: a size that
/// differs from the one recorded is a [`SizeFinding::SizeMismatch`], which says
/// only that the bytes need reading.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SizeFinding {
    /// The record says the bytes are stored, and they are as long as the add
    /// stated.
    Healthy,
    /// The record says the bytes are stored, and they are not as long as the
    /// add stated.
    SizeMismatch {
        /// How long the stored bytes are.
        stored: ByteSize,
        /// The add the record stated.
        recorded: Recorded<Addition>,
    },
    /// There are bytes and the record does not say they are stored.
    Unexpected(Unexpected),
    /// There are no bytes.
    Absent(Absence),
}

impl SizeFinding {
    /// Judges what was `measured` against the `content` of the record.
    #[must_use]
    pub fn judge(measured: Measured, content: &Content) -> Self {
        match measured {
            Measured::Missing => Self::Absent(Expectation::of(content).absence()),
            Measured::Size(stored) => match Expectation::of(content).when_found() {
                Presence::Expected(recorded) if *recorded.value().size() == stored => Self::Healthy,
                Presence::Expected(recorded) => Self::SizeMismatch { stored, recorded },
                Presence::Unexpected(unexpected) => Self::Unexpected(unexpected),
            },
        }
    }
}

/// What a check of one document found, by the kind of check that was made.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Finding<I, C> {
    /// The bytes were read.
    Read(ReadFinding<I, C>),
    /// Only the size of the bytes was asked.
    Size(SizeFinding),
}

impl<I, C> Finding<I, C> {
    /// The same finding without the bytes and without what was kept of them.
    #[must_use]
    pub fn forget(self) -> Finding<(), ()> {
        match self {
            Self::Read(finding) => Finding::Read(finding.forget()),
            Self::Size(finding) => Finding::Size(finding),
        }
    }
}

/// What to do to one document: read its bytes, or only ask their size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Check {
    /// Read the bytes and hash them.
    Read,
    /// Ask the size without reading.
    Size,
}

/// How much of a location a verify looks into.
///
/// [`Level::check`] decides, for each id, whether it is read or only sized.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Every document is only sized: it is there, and as long as it was said
    /// to be.
    Exists,
    /// Every document is read and hashed.
    Content,
    /// The documents a [`Sample`] takes are read and hashed, the rest are
    /// only sized.
    Sample(Sample),
}

impl Level {
    /// What to do to the document `id` at this level.
    #[must_use]
    pub fn check(&self, id: &DocumentId) -> Check {
        match self {
            Self::Exists => Check::Size,
            Self::Content => Check::Read,
            Self::Sample(sample) => sample.check(id),
        }
    }
}

/// One part of a location, cut by id: part `part` of `of`.
///
/// The first 8 bytes of an id are read as a big-endian `u64`; the document is
/// in the part that equals that number modulo `of`. Ids are digests, so the
/// parts are about equal in size, and running every part from `0` to `of - 1`
/// reads every document once. A sample takes the same documents whenever it is
/// asked, so two runs of one part agree on which documents they read.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sample {
    part: u64,
    of: NonZeroU64,
}

impl Sample {
    /// Part `part` of `of`, counting from zero.
    ///
    /// # Errors
    ///
    /// [`SampleError::NoParts`] when `of` is zero, and
    /// [`SampleError::PartOutOfRange`] when `part` is not less than `of`.
    pub fn new(part: u64, of: u64) -> Result<Self, SampleError> {
        let of = NonZeroU64::new(of).ok_or(SampleError::NoParts)?;
        if part >= of.get() {
            return Err(SampleError::PartOutOfRange { part, of: of.get() });
        }
        Ok(Self { part, of })
    }

    /// Which part this is, counting from zero.
    #[must_use]
    pub fn part(&self) -> u64 {
        self.part
    }

    /// How many parts there are.
    #[must_use]
    pub fn of(&self) -> u64 {
        self.of.get()
    }

    /// [`Check::Read`] when `id` is in this part, [`Check::Size`] when it is
    /// not.
    #[must_use]
    pub fn check(&self, id: &DocumentId) -> Check {
        let [a, b, c, d, e, f, g, h, ..] = *id.as_bytes();
        let number = u64::from_be_bytes([a, b, c, d, e, f, g, h]);
        if number % self.of.get() == self.part {
            Check::Read
        } else {
            Check::Size
        }
    }
}

/// A [`Sample`] that cannot be made.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Error)]
pub enum SampleError {
    /// There are no parts to take one of. Use one part or more.
    #[error("a sample has to be one part of one or more")]
    NoParts,
    /// The part is not one of the parts. Parts are counted from zero, so the
    /// last is one less than how many there are.
    #[error("part {part} is not one of {of} parts, counting from zero")]
    PartOutOfRange {
        /// The part that was asked for.
        part: u64,
        /// How many parts there are.
        of: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entry::{Entry, EntryKind};
    use crate::domain::record::{Decoded, Record};
    use crate::domain::value::{Actor, MediaType, Reason, Timestamp};

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn entry(ms: i64, kind: EntryKind) -> Decoded {
        Decoded::Entry(
            Entry::new(
                id(1),
                Timestamp::from_unix_millis(ms),
                Actor::new("a").expect("valid actor"),
                kind,
            )
            .expect("well formed"),
        )
    }

    fn added(size: u64) -> EntryKind {
        EntryKind::Added(Addition::new(
            ByteSize::new(size),
            MediaType::new("text/plain").expect("valid media type"),
            None,
        ))
    }

    fn removed() -> EntryKind {
        EntryKind::Removed(Reason::new("gone").expect("valid reason"))
    }

    fn set_aside() -> EntryKind {
        EntryKind::SetAside { actual: id(9) }
    }

    fn content_of(kinds: Vec<EntryKind>) -> Content {
        let items = kinds
            .into_iter()
            .enumerate()
            .map(|(i, kind)| entry(i64::try_from(i).expect("fits"), kind));
        Record::fold(id(1), items).content().clone()
    }

    fn stored() -> Content {
        content_of(vec![added(5)])
    }

    fn absent() -> Content {
        content_of(vec![])
    }

    fn removed_content() -> Content {
        content_of(vec![added(5), removed()])
    }

    fn set_aside_content() -> Content {
        content_of(vec![added(5), set_aside()])
    }

    fn addition_of(content: &Content) -> Recorded<Addition> {
        match content {
            Content::Stored(addition) => addition.clone(),
            other => panic!("unexpected {other:?}"),
        }
    }

    fn removal_of(content: &Content) -> Removal {
        match content {
            Content::Removed(removal) => removal.clone(),
            other => panic!("unexpected {other:?}"),
        }
    }

    /// The contents that do not say the bytes are stored.
    fn not_stored_contents() -> Vec<Content> {
        vec![
            absent(),
            removed_content(),
            set_aside_content(),
            content_of(vec![set_aside()]),
            content_of(vec![removed()]),
        ]
    }

    // ---- Expectation ----

    #[test]
    fn expectation_of_a_stored_content_is_stored_and_of_every_other_is_not_expected() {
        let stored = stored();
        assert_eq!(
            Expectation::of(&stored),
            Expectation::Stored(addition_of(&stored))
        );
        for content in not_stored_contents() {
            assert_eq!(
                Expectation::of(&content),
                Expectation::NotExpected(content.clone())
            );
        }
    }

    #[test]
    fn absence_is_missing_for_a_stored_content_and_not_stored_for_every_other() {
        let stored = stored();
        assert_eq!(
            Expectation::of(&stored).absence(),
            Absence::Missing(addition_of(&stored))
        );
        for content in not_stored_contents() {
            assert_eq!(
                Expectation::of(&content).absence(),
                Absence::NotStored(content.clone())
            );
        }
    }

    #[test]
    fn found_bytes_are_expected_for_stored_and_say_why_not_otherwise() {
        let stored = stored();
        assert_eq!(
            Expectation::of(&stored).when_found(),
            Presence::Expected(addition_of(&stored))
        );

        let after_removal = removed_content();
        assert_eq!(
            Expectation::of(&after_removal).when_found(),
            Presence::Unexpected(Unexpected::UnfinishedRemoval(removal_of(&after_removal)))
        );
        // A removal with nothing before it is a removal all the same.
        let bare = content_of(vec![removed()]);
        assert_eq!(
            Expectation::of(&bare).when_found(),
            Presence::Unexpected(Unexpected::UnfinishedRemoval(removal_of(&bare)))
        );

        for content in [absent(), set_aside_content(), content_of(vec![set_aside()])] {
            assert_eq!(
                Expectation::of(&content).when_found(),
                Presence::Unexpected(Unexpected::Unrecorded)
            );
        }
    }

    #[test]
    fn a_stored_content_put_in_not_expected_by_hand_reads_as_unrecorded() {
        assert_eq!(
            Expectation::NotExpected(stored()).when_found(),
            Presence::Unexpected(Unexpected::Unrecorded)
        );
    }

    // ---- ReadFinding::judge: every row ----

    type Read = ReadFinding<&'static str, u8>;

    fn intact() -> Inspected<&'static str, u8> {
        Inspected::Intact("bytes")
    }

    fn corrupt() -> Inspected<&'static str, u8> {
        Inspected::Corrupt {
            actual: id(7),
            held: 3,
        }
    }

    fn missing() -> Inspected<&'static str, u8> {
        Inspected::Missing
    }

    #[test]
    fn a_read_of_intact_bytes_is_healthy_when_the_record_says_stored() {
        assert_eq!(Read::judge(intact(), &stored()), Read::Healthy("bytes"));
    }

    #[test]
    fn a_read_of_intact_bytes_the_record_does_not_say_are_stored_is_unexpected() {
        let removed = removed_content();
        assert_eq!(
            Read::judge(intact(), &removed),
            Read::Unexpected(Unexpected::UnfinishedRemoval(removal_of(&removed)), "bytes")
        );
        for content in [absent(), set_aside_content()] {
            assert_eq!(
                Read::judge(intact(), &content),
                Read::Unexpected(Unexpected::Unrecorded, "bytes")
            );
        }
    }

    #[test]
    fn a_read_of_corrupt_bytes_is_corrupt_whatever_the_record_says_and_keeps_the_content() {
        let mut contents = not_stored_contents();
        contents.push(stored());
        for content in contents {
            match Read::judge(corrupt(), &content) {
                ReadFinding::Corrupt(corruption) => {
                    assert_eq!(corruption.actual(), &id(7));
                    assert_eq!(corruption.was(), &content);
                    assert_eq!(corruption.held(), &3);
                    assert_eq!(corruption.expectation(), Expectation::of(&content));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn a_read_that_found_no_bytes_is_missing_for_stored_and_not_stored_for_every_other() {
        let stored = stored();
        assert_eq!(
            Read::judge(missing(), &stored),
            Read::Absent(Absence::Missing(addition_of(&stored)))
        );
        for content in not_stored_contents() {
            assert_eq!(
                Read::judge(missing(), &content),
                Read::Absent(Absence::NotStored(content.clone()))
            );
        }
    }

    #[test]
    fn a_read_finding_forgets_the_bytes_and_what_was_kept_of_them_and_nothing_else() {
        let stored = stored();
        assert_eq!(
            Read::judge(intact(), &stored).forget(),
            ReadFinding::Healthy(())
        );
        assert_eq!(
            Read::judge(intact(), &absent()).forget(),
            ReadFinding::Unexpected(Unexpected::Unrecorded, ())
        );
        assert_eq!(
            Read::judge(missing(), &stored).forget(),
            ReadFinding::Absent(Absence::Missing(addition_of(&stored)))
        );
        let (forgotten, held) = match Read::judge(corrupt(), &stored) {
            ReadFinding::Corrupt(corruption) => corruption.split(),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(held, 3);
        assert_eq!(forgotten.actual(), &id(7));
        assert_eq!(forgotten.was(), &stored);
        assert_eq!(forgotten.held(), &());
        assert_eq!(
            Read::judge(corrupt(), &stored).forget(),
            ReadFinding::Corrupt(forgotten)
        );
    }

    // ---- SizeFinding::judge: every row ----

    #[test]
    fn a_size_equal_to_the_recorded_one_is_healthy() {
        assert_eq!(
            SizeFinding::judge(Measured::Size(ByteSize::new(5)), &stored()),
            SizeFinding::Healthy
        );
    }

    #[test]
    fn a_size_different_from_the_recorded_one_is_a_mismatch_in_either_direction() {
        let stored = stored();
        for n in [0, 4, 6, u64::MAX] {
            assert_eq!(
                SizeFinding::judge(Measured::Size(ByteSize::new(n)), &stored),
                SizeFinding::SizeMismatch {
                    stored: ByteSize::new(n),
                    recorded: addition_of(&stored),
                }
            );
        }
    }

    #[test]
    fn a_size_the_record_does_not_expect_is_unexpected_whatever_the_size() {
        let removed = removed_content();
        for n in [0, 5, 6] {
            let size = || Measured::Size(ByteSize::new(n));
            assert_eq!(
                SizeFinding::judge(size(), &removed),
                SizeFinding::Unexpected(Unexpected::UnfinishedRemoval(removal_of(&removed)))
            );
            for content in [absent(), set_aside_content()] {
                assert_eq!(
                    SizeFinding::judge(size(), &content),
                    SizeFinding::Unexpected(Unexpected::Unrecorded)
                );
            }
        }
    }

    #[test]
    fn a_size_that_found_no_bytes_is_missing_for_stored_and_not_stored_for_every_other() {
        let stored = stored();
        assert_eq!(
            SizeFinding::judge(Measured::Missing, &stored),
            SizeFinding::Absent(Absence::Missing(addition_of(&stored)))
        );
        for content in not_stored_contents() {
            assert_eq!(
                SizeFinding::judge(Measured::Missing, &content),
                SizeFinding::Absent(Absence::NotStored(content.clone()))
            );
        }
    }

    #[test]
    fn the_rows_both_judges_share_are_the_same_in_both() {
        let mut contents = not_stored_contents();
        contents.push(stored());
        for content in contents {
            let absent_read = Read::judge(missing(), &content);
            let absent_size = SizeFinding::judge(Measured::Missing, &content);
            assert_eq!(
                absent_read,
                match absent_size {
                    SizeFinding::Absent(absence) => ReadFinding::Absent(absence),
                    other => panic!("unexpected {other:?}"),
                }
            );
        }
        for content in not_stored_contents() {
            let read = Read::judge(intact(), &content);
            let size = SizeFinding::judge(Measured::Size(ByteSize::new(5)), &content);
            match (read, size) {
                (ReadFinding::Unexpected(a, _), SizeFinding::Unexpected(b)) => assert_eq!(a, b),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn a_finding_forgets_what_it_holds_in_either_kind() {
        let read: Finding<&str, u8> = Finding::Read(Read::judge(intact(), &stored()));
        assert_eq!(read.forget(), Finding::Read(ReadFinding::Healthy(())));
        let size: Finding<&str, u8> = Finding::Size(SizeFinding::Healthy);
        assert_eq!(size.forget(), Finding::Size(SizeFinding::Healthy));
    }

    // ---- Level and Sample ----

    fn id_with_prefix(prefix: [u8; 8]) -> DocumentId {
        let mut bytes = [0xAB; 32];
        bytes[..8].copy_from_slice(&prefix);
        DocumentId::from_bytes(bytes)
    }

    #[test]
    fn exists_sizes_every_id_and_content_reads_every_id() {
        for n in 0..=255 {
            assert_eq!(Level::Exists.check(&id(n)), Check::Size);
            assert_eq!(Level::Content.check(&id(n)), Check::Read);
        }
    }

    #[test]
    fn a_sample_is_made_from_a_part_less_than_how_many_there_are() {
        assert_eq!(Sample::new(0, 0), Err(SampleError::NoParts));
        assert_eq!(Sample::new(5, 0), Err(SampleError::NoParts));
        assert_eq!(
            Sample::new(3, 3),
            Err(SampleError::PartOutOfRange { part: 3, of: 3 })
        );
        assert_eq!(
            Sample::new(9, 3),
            Err(SampleError::PartOutOfRange { part: 9, of: 3 })
        );
        let sample = Sample::new(2, 3).expect("a part of three");
        assert_eq!((sample.part(), sample.of()), (2, 3));
        assert!(Sample::new(0, 1).is_ok());
        assert!(Sample::new(u64::MAX - 1, u64::MAX).is_ok());
    }

    #[test]
    fn a_sample_reads_the_first_eight_bytes_of_an_id_as_a_big_endian_number() {
        // 0x0000_0000_0000_0102 is 258: 258 % 5 is 3, and 258 % 256 is 2. In
        // little-endian the number would be 0x0201_0000_0000_0000, which is a
        // multiple of 256 and so in part 0 of 256.
        let id = id_with_prefix([0, 0, 0, 0, 0, 0, 1, 2]);
        for part in 0..5 {
            let expected = if part == 3 { Check::Read } else { Check::Size };
            assert_eq!(
                Level::Sample(Sample::new(part, 5).expect("a part")).check(&id),
                expected
            );
        }
        assert_eq!(Sample::new(2, 256).expect("a part").check(&id), Check::Read);
        assert_eq!(Sample::new(0, 256).expect("a part").check(&id), Check::Size);
    }

    #[test]
    fn a_sample_does_not_look_past_the_first_eight_bytes() {
        let mut other = [0xAB; 32];
        other[..8].copy_from_slice(&[0, 0, 0, 0, 0, 0, 1, 2]);
        other[8..].fill(0x11);
        let sample = Sample::new(3, 5).expect("a part");
        assert_eq!(
            sample.check(&id_with_prefix([0, 0, 0, 0, 0, 0, 1, 2])),
            sample.check(&DocumentId::from_bytes(other))
        );
    }

    #[test]
    fn the_parts_of_a_sample_read_every_id_exactly_once() {
        let ids: Vec<DocumentId> = (0..=255)
            .map(id)
            .chain((0..40).map(|n| DocumentId::digest(&[n])))
            .collect();
        for of in [1, 2, 3, 7, 16] {
            for id in &ids {
                let reads = (0..of)
                    .filter(|part| Sample::new(*part, of).expect("a part").check(id) == Check::Read)
                    .count();
                assert_eq!(reads, 1, "{id} in {of} parts");
            }
        }
    }

    #[test]
    fn one_part_of_one_reads_everything() {
        let level = Level::Sample(Sample::new(0, 1).expect("a part"));
        for n in 0..=255 {
            assert_eq!(level.check(&id(n)), Check::Read);
        }
    }

    #[test]
    fn a_sample_error_says_what_to_fix() {
        assert_eq!(
            SampleError::NoParts.to_string(),
            "a sample has to be one part of one or more"
        );
        assert_eq!(
            SampleError::PartOutOfRange { part: 3, of: 3 }.to_string(),
            "part 3 is not one of 3 parts, counting from zero"
        );
    }
}
