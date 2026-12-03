//! [`Library`]: the use cases over one [`Location`]. Which decisions they make
//! and in what order is written in the [`app`](super) module doc.

use bytes::Bytes;
use thiserror::Error;

use super::page::{Next, Page, PageSize, Start};
use super::port::{Clock, Created, DigestError, Digester, Location, LocationError, Version};
use crate::domain::{
    Absence, Actor, Addition, ByteSize, Content, DocumentId, Entry, EntryError, EntryKind,
    Expectation, FileName, Inspected, MediaType, Origin, ReadFinding, Reason, Record, Recorded,
    TimeError, Unexpected, Uri,
};

/// What a client offers to add: the id it says the bytes have, the size it says
/// they are, and the bytes.
///
/// Nothing here is believed. [`Library::add`] hashes the bytes and counts
/// them, and refuses the upload when either differs from what was claimed.
#[derive(Clone, Debug)]
pub struct Upload {
    claimed: DocumentId,
    size: ByteSize,
    bytes: Bytes,
}

impl Upload {
    /// Gathers what the client claims and the bytes it sent. It checks
    /// nothing; [`Library::add`] does.
    #[must_use]
    pub fn new(claimed: DocumentId, size: ByteSize, bytes: Bytes) -> Self {
        Self {
            claimed,
            size,
            bytes,
        }
    }
}

/// Why [`inspect`] could not tell. Each use case turns it into its own error.
pub(super) enum InspectError {
    Digest(DigestError),
    Location(LocationError),
}

impl From<DigestError> for InspectError {
    fn from(error: DigestError) -> Self {
        Self::Digest(error)
    }
}

impl From<LocationError> for InspectError {
    fn from(error: LocationError) -> Self {
        Self::Location(error)
    }
}

/// Whether the bytes stored under `id` are intact: the one place that compares
/// what is stored with the name it is stored under.
///
/// It makes one call to [`Location::bytes`], so that the [`Version`] it
/// carries for corrupt bytes is the version of the bytes that were hashed.
/// What the finding means is decided by
/// [`ReadFinding::judge`], not here.
pub(super) async fn inspect<L: Location, D: Digester>(
    location: &L,
    digester: &D,
    id: &DocumentId,
) -> Result<Inspected<Bytes, Version>, InspectError> {
    let Some(stored) = location.bytes(id).await? else {
        return Ok(Inspected::Missing);
    };
    let (bytes, version) = stored.into_parts();
    let actual = digester.digest(bytes.clone()).await?;
    if actual == *id {
        Ok(Inspected::Intact(bytes))
    } else {
        Ok(Inspected::Corrupt {
            actual,
            held: version,
        })
    }
}

/// What [`Library::get`] answers for a read of the bytes under the id of a
/// document whose record says `content`: the table in the [`app`](super)
/// module doc.
fn fetched(finding: ReadFinding<Bytes, Version>, content: &Content) -> Fetched {
    match finding {
        // Healthy is made only for a record that says stored, so the add is there;
        // `Expectation::of` is where that is decided, and a content that is not
        // stored would be the `NotStored` row, whatever was read.
        ReadFinding::Healthy(bytes) => match Expectation::of(content) {
            Expectation::Stored(added) => Fetched::Bytes { bytes, added },
            Expectation::NotExpected(was) => Fetched::NotStored(was),
        },
        ReadFinding::Absent(Absence::Missing(addition)) => Fetched::Missing(addition),
        ReadFinding::Corrupt(corruption) => match corruption.expectation() {
            Expectation::Stored(addition) => Fetched::Corrupt(addition),
            Expectation::NotExpected(was) => Fetched::NotStored(was),
        },
        ReadFinding::Absent(Absence::NotStored(not_stored)) => Fetched::NotStored(not_stored),
        ReadFinding::Unexpected(..) => Fetched::NotStored(content.clone()),
    }
}

/// Whether [`Library::add`] stored the bytes or found them already stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BytesWrite {
    /// The bytes were not in the location, and were written and read back.
    Written,
    /// The bytes were in the location and hashed to the id, so nothing was
    /// written. This includes bytes that a concurrent add wrote first.
    AlreadyIntact,
}

/// Which entries [`Library::add`] wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrote {
    /// The document was not stored, so the add was recorded together with its
    /// origin.
    AdditionAndOrigin,
    /// The document was already stored, so only the origin was recorded (rule 1
    /// of the model). The media type and the file name of this add were not
    /// recorded anywhere.
    OriginOnly,
}

/// What [`Library::add`] did, and the record afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    record: Record,
    bytes: BytesWrite,
    wrote: Wrote,
}

impl Added {
    /// The record of the document, read back after the entries were written.
    /// Conflicts and partiality show here.
    #[must_use]
    pub fn record(&self) -> &Record {
        &self.record
    }

    /// Whether the bytes were written or already there.
    #[must_use]
    pub fn bytes(&self) -> BytesWrite {
        self.bytes
    }

    /// Which entries were written.
    #[must_use]
    pub fn wrote(&self) -> Wrote {
        self.wrote
    }
}

/// What [`Library::get`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    /// The document is stored, and these bytes hash to its id. `added` is the add
    /// the record states for them (the first add that is in force), which is
    /// where a caller reads their media type and file name without reading the
    /// record again.
    Bytes {
        /// The bytes, which hash to the id of the document.
        bytes: Bytes,
        /// What the record says about them: their size, media type and file name,
        /// and when and by whom it was recorded.
        added: Recorded<Addition>,
    },
    /// The record does not say the document is stored: no add was seen, or the
    /// bytes were removed. The content says which.
    NotStored(Content),
    /// The record says the document is stored, as this add stated, but the
    /// location has no bytes for it.
    Missing(Recorded<Addition>),
    /// The record says the document is stored, as this add stated, but the
    /// bytes in the location do not hash to its id. They are not returned.
    Corrupt(Recorded<Addition>),
}

/// What [`Library::remove`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removed {
    /// The removal was recorded and the bytes were deleted, or were already
    /// gone. The record is the one read back.
    Removed(Record),
    /// The removal had been recorded by an earlier call that did not delete the
    /// bytes; this call deleted them. No entry was written.
    Completed(Record),
    /// There was nothing to do: no bytes, and no stored document to remove. No
    /// entry was written.
    NothingToRemove(Record),
}

/// [`Library::add`] could not store the upload.
#[derive(Debug, Error)]
pub enum AddError {
    /// The bytes do not hash to the id the client claimed. Nothing was
    /// written. Send the id of these bytes, or the bytes that have that id.
    #[error("the bytes hash to {actual}, not the claimed {claimed}")]
    DigestMismatch {
        /// The id the client claimed.
        claimed: DocumentId,
        /// The id the bytes hash to.
        actual: DocumentId,
    },
    /// The bytes are not as long as the client claimed. Nothing was written.
    /// Send the length of these bytes.
    #[error("the bytes are {actual} long, not the claimed {}", .claimed.get())]
    SizeMismatch {
        /// The size the client claimed.
        claimed: ByteSize,
        /// The number of bytes received. It is a `usize`, the length of the
        /// bytes in memory, because a length that does not fit in the size a
        /// claim is made in is also a mismatch.
        actual: usize,
    },
    /// The bytes stored under the id do not hash to it. They are not replaced
    /// and no entry was written. A corrupt object is set aside by verify, not
    /// by add (rule 12 of the model); add again once it has been.
    #[error("the bytes stored under {id} do not hash to it")]
    CorruptInLocation {
        /// The id the stored bytes are under.
        id: DocumentId,
    },
    /// After the write, the bytes read back from the location were missing or
    /// did not hash to the id, so the write is not acknowledged and no entry
    /// was written. The location failed to keep what it was given; try the add
    /// again.
    #[error("the bytes read back from the location for {id} are not intact")]
    ReadBackMismatch {
        /// The id the bytes were written under.
        id: DocumentId,
    },
    /// An entry could not be made. A derived origin names the document it is
    /// made from, and that cannot be the document itself. Nothing was written,
    /// neither bytes nor entries: send an origin that names another document.
    #[error(transparent)]
    Entry(#[from] EntryError),
    /// No time after the entries already read can be made. Nothing was written,
    /// neither bytes nor entries. Fix the clock, or the stored entry whose time
    /// is the largest a [`Timestamp`](crate::domain::Timestamp) holds.
    #[error(transparent)]
    Time(#[from] TimeError),
    /// The digest was not computed.
    #[error(transparent)]
    Digest(#[from] DigestError),
    /// The location failed.
    #[error(transparent)]
    Location(#[from] LocationError),
}

impl From<InspectError> for AddError {
    fn from(error: InspectError) -> Self {
        match error {
            InspectError::Digest(error) => Self::Digest(error),
            InspectError::Location(error) => Self::Location(error),
        }
    }
}

/// [`Library::get`] could not answer.
#[derive(Debug, Error)]
pub enum GetError {
    /// The digest was not computed.
    #[error(transparent)]
    Digest(#[from] DigestError),
    /// The location failed.
    #[error(transparent)]
    Location(#[from] LocationError),
}

impl From<InspectError> for GetError {
    fn from(error: InspectError) -> Self {
        match error {
            InspectError::Digest(error) => Self::Digest(error),
            InspectError::Location(error) => Self::Location(error),
        }
    }
}

/// [`Library::link`] or [`Library::unlink`] could not write.
#[derive(Debug, Error)]
pub enum LinkError {
    /// The document is not stored, so nothing was written. Links go on a stored
    /// document: add its bytes first, or add them again after a removal.
    #[error("the document is not stored")]
    NotStored {
        /// The state of the document's bytes.
        content: Content,
    },
    /// The entry could not be made. The domain refuses an entry that
    /// contradicts itself, and the kinds written here cannot, so this keeps
    /// that refusal from being dropped.
    #[error(transparent)]
    Entry(#[from] EntryError),
    /// No time after the entries already read can be made.
    #[error(transparent)]
    Time(#[from] TimeError),
    /// The location failed.
    #[error(transparent)]
    Location(#[from] LocationError),
}

/// [`Library::remove`] could not remove.
#[derive(Debug, Error)]
pub enum RemoveError {
    /// The bytes stored under the id do not hash to it, so they are neither
    /// deleted nor recorded as removed. A corrupt object is set aside by
    /// verify, not by remove (rule 12 of the model); remove again once it has
    /// been.
    #[error("the bytes stored under {id} do not hash to it")]
    Corrupt {
        /// The id the stored bytes are under.
        id: DocumentId,
    },
    /// The entry could not be made. The domain refuses an entry that
    /// contradicts itself, and the kind written here cannot, so this keeps that
    /// refusal from being dropped.
    #[error(transparent)]
    Entry(#[from] EntryError),
    /// No time after the entries already read can be made.
    #[error(transparent)]
    Time(#[from] TimeError),
    /// The digest was not computed.
    #[error(transparent)]
    Digest(#[from] DigestError),
    /// The location failed.
    #[error(transparent)]
    Location(#[from] LocationError),
}

impl From<InspectError> for RemoveError {
    fn from(error: InspectError) -> Self {
        match error {
            InspectError::Digest(error) => Self::Digest(error),
            InspectError::Location(error) => Self::Location(error),
        }
    }
}

/// The use cases over one [`Location`], with a [`Clock`] and a [`Digester`].
///
/// The location is closed over one space and the caller chooses which; the
/// actor and whether deleting is allowed are the caller's too. What each use
/// case decides, and in what order it writes, is in the [`app`](super) module
/// doc.
#[derive(Debug)]
pub struct Library<L, C, D> {
    pub(super) location: L,
    pub(super) clock: C,
    pub(super) digester: D,
}

impl<L: Location, C: Clock, D: Digester> Library<L, C, D> {
    /// Makes the use cases over `location`.
    #[must_use]
    pub fn new(location: L, clock: C, digester: D) -> Self {
        Self {
            location,
            clock,
            digester,
        }
    }

    /// Adds a document, or records another origin of one already stored.
    ///
    /// The bytes are accepted only when they hash to the claimed id and are as
    /// long as claimed; the write is acknowledged only when the bytes read back
    /// from the location hash to the id (rule 11 of the model). The time of the
    /// entries is [`Record::next_at`] (rule 10), and it and the entries are made
    /// before anything is written, so a time or an entry that cannot be made
    /// refuses the add with nothing written. The entries are written after the
    /// bytes are found intact.
    /// `media_type` and `file_name` are recorded only when the document was not
    /// already stored; [`Added::wrote`] says which happened. A document with
    /// conflicts or a partial record is added to all the same, and the returned
    /// record shows them.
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
        actor: Actor,
    ) -> Result<Added, AddError> {
        let Upload {
            claimed,
            size,
            bytes,
        } = upload;

        let actual = self.digester.digest(bytes.clone()).await?;
        if actual != claimed {
            return Err(AddError::DigestMismatch { claimed, actual });
        }
        // A length that does not fit in a `u64` is not the claimed size, so the
        // failed conversion is a mismatch and no default value stands in for it.
        if !u64::try_from(bytes.len()).is_ok_and(|received| received == size.get()) {
            return Err(AddError::SizeMismatch {
                claimed: size,
                actual: bytes.len(),
            });
        }

        // Everything that can refuse the add without a write is settled before
        // the first write: the time, and the entries it will write.
        let record = self.record(&claimed).await?;
        let at = record.next_at(self.clock.now())?;
        let origin_entry = Entry::new(
            claimed.clone(),
            at.clone(),
            actor.clone(),
            EntryKind::Origin(origin),
        )?;
        let added_entry = match Expectation::of(record.content()) {
            Expectation::Stored(_) => None,
            Expectation::NotExpected(_) => Some(Entry::new(
                claimed.clone(),
                at,
                actor,
                EntryKind::Added(Addition::new(size, media_type, file_name)),
            )?),
        };

        let before = ReadFinding::judge(
            inspect(&self.location, &self.digester, &claimed).await?,
            record.content(),
        );
        let bytes_write = match before {
            ReadFinding::Healthy(_) | ReadFinding::Unexpected(..) => BytesWrite::AlreadyIntact,
            ReadFinding::Corrupt(_) => return Err(AddError::CorruptInLocation { id: claimed }),
            ReadFinding::Absent(_) => {
                let created = self.location.create_bytes(&claimed, bytes).await?;
                let after = ReadFinding::judge(
                    inspect(&self.location, &self.digester, &claimed).await?,
                    record.content(),
                );
                match after {
                    ReadFinding::Healthy(_) | ReadFinding::Unexpected(..) => match created {
                        Created::Created => BytesWrite::Written,
                        Created::AlreadyExists => BytesWrite::AlreadyIntact,
                    },
                    ReadFinding::Corrupt(_) | ReadFinding::Absent(_) => {
                        return Err(AddError::ReadBackMismatch { id: claimed });
                    }
                }
            }
        };

        let wrote = if let Some(added) = &added_entry {
            self.location.append(added).await?;
            Wrote::AdditionAndOrigin
        } else {
            Wrote::OriginOnly
        };
        self.location.append(&origin_entry).await?;

        Ok(Added {
            record: self.record(&claimed).await?,
            bytes: bytes_write,
            wrote,
        })
    }

    /// The record of a document: what is known about it besides its bytes.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the entries cannot be read.
    pub async fn record(&self, id: &DocumentId) -> Result<Record, LocationError> {
        let items = self.location.entries(id).await?;
        Ok(Record::fold(id.clone(), items))
    }

    /// The bytes of a document, only when the record says it is stored and the
    /// bytes in the location hash to its id, together with the add the record
    /// states for them ([`Fetched::Bytes`]); otherwise [`Fetched`] says why not.
    ///
    /// # Errors
    ///
    /// See [`GetError`].
    pub async fn get(&self, id: &DocumentId) -> Result<Fetched, GetError> {
        let record = self.record(id).await?;
        // When the record does not say the bytes are stored, every row of the
        // table in the `app` module doc answers `NotStored` with the content
        // whatever is read, so nothing is read. That is the table, not a second
        // judgement: `a_get_that_does_not_read_agrees_with_the_table` checks it.
        if let Expectation::NotExpected(content) = Expectation::of(record.content()) {
            return Ok(Fetched::NotStored(content));
        }
        let inspected = inspect(&self.location, &self.digester, id).await?;
        Ok(fetched(
            ReadFinding::judge(inspected, record.content()),
            record.content(),
        ))
    }

    /// Every document that has bytes or entries in the location, in order, each
    /// once.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the location cannot list.
    pub async fn list(&self) -> Result<Vec<DocumentId>, LocationError> {
        let mut documents = self.location.documents().await?;
        documents.sort();
        documents.dedup();
        Ok(documents)
    }

    /// One page of the records of the documents of the location, in the order
    /// of their ids: up to `size` documents, from `start`.
    ///
    /// The page says whether there is more ([`Page::next`]), and the next page
    /// starts after the id it names. Nobody works that out from a count.
    ///
    /// The work is not bounded by the page. Every page lists the whole space
    /// once ([`Library::list`], one call of [`Location::documents`]) and then
    /// reads the records of up to `size` documents one after another, each by
    /// the reads of [`Library::record`]. So the time of one page grows with the
    /// size of the space and with the number of documents on the page times the
    /// entries of each, and a walk through every page lists the whole space
    /// once for each page.
    ///
    /// A walk is not a snapshot. A document added or removed between two pages
    /// can appear in a later page or not, and an id is never in two pages,
    /// because a page holds only the ids greater than its start.
    ///
    /// # Errors
    ///
    /// A [`LocationError`] when the location cannot list, or when the record of
    /// any document of the page cannot be read. A page with a record missing is
    /// not returned as a success.
    pub async fn summaries(&self, start: &Start, size: PageSize) -> Result<Page, LocationError> {
        let ids = self.list().await?;
        let from = match start {
            Start::First => 0,
            Start::After(after) => ids.partition_point(|id| id <= after),
        };
        let rest = ids.get(from..).unwrap_or_default();
        // A page size is at most `PageSize::MAX`, so the conversion cannot fail;
        // when it does, the page is as long as the rest.
        let wanted = usize::try_from(size.get()).unwrap_or(usize::MAX);
        let taken = rest.get(..wanted).unwrap_or(rest);
        let mut records = Vec::with_capacity(taken.len());
        for id in taken {
            records.push(self.record(id).await?);
        }
        let next = match (rest.len() > taken.len(), taken.last()) {
            (true, Some(last)) => Next::After(last.clone()),
            (true, None) | (false, _) => Next::End,
        };
        Ok(Page::new(records, next))
    }

    /// Attaches `uri` to a stored document, and returns the record after.
    ///
    /// # Errors
    ///
    /// See [`LinkError`].
    pub async fn link(&self, id: &DocumentId, uri: Uri, actor: Actor) -> Result<Record, LinkError> {
        self.write_to_stored(id, EntryKind::LinkAdded(uri), actor)
            .await
    }

    /// Takes `uri` off a stored document, and returns the record after.
    ///
    /// # Errors
    ///
    /// See [`LinkError`].
    pub async fn unlink(
        &self,
        id: &DocumentId,
        uri: Uri,
        actor: Actor,
    ) -> Result<Record, LinkError> {
        self.write_to_stored(id, EntryKind::LinkRemoved(uri), actor)
            .await
    }

    /// Removes a document's bytes and records why, in the way the table in the
    /// [`app`](super) module doc gives for what is stored and what the record
    /// says. The entry is written before the bytes are deleted.
    ///
    /// Whether the caller may remove is for the caller to decide before this
    /// is called.
    ///
    /// # Errors
    ///
    /// See [`RemoveError`].
    pub async fn remove(
        &self,
        id: &DocumentId,
        reason: Reason,
        actor: Actor,
    ) -> Result<Removed, RemoveError> {
        let record = self.record(id).await?;
        let finding = ReadFinding::judge(
            inspect(&self.location, &self.digester, id).await?,
            record.content(),
        );
        match finding {
            ReadFinding::Corrupt(_) => Err(RemoveError::Corrupt { id: id.clone() }),
            ReadFinding::Healthy(_) | ReadFinding::Unexpected(Unexpected::Unrecorded, _) => {
                self.write_removal(&record, reason, actor).await?;
                self.location.delete_bytes(id).await?;
                Ok(Removed::Removed(self.record(id).await?))
            }
            ReadFinding::Unexpected(Unexpected::UnfinishedRemoval(_), _) => {
                self.location.delete_bytes(id).await?;
                Ok(Removed::Completed(record))
            }
            ReadFinding::Absent(Absence::Missing(_)) => {
                self.write_removal(&record, reason, actor).await?;
                Ok(Removed::Removed(self.record(id).await?))
            }
            ReadFinding::Absent(Absence::NotStored(_)) => Ok(Removed::NothingToRemove(record)),
        }
    }

    /// Writes one entry of `kind` about a document whose record says it is
    /// stored, and returns the record read back.
    async fn write_to_stored(
        &self,
        id: &DocumentId,
        kind: EntryKind,
        actor: Actor,
    ) -> Result<Record, LinkError> {
        let record = self.record(id).await?;
        if let Expectation::NotExpected(content) = Expectation::of(record.content()) {
            return Err(LinkError::NotStored { content });
        }
        let at = record.next_at(self.clock.now())?;
        let entry = Entry::new(id.clone(), at, actor, kind)?;
        self.location.append(&entry).await?;
        Ok(self.record(id).await?)
    }

    /// Writes the entry that records a removal, after the entries `record`
    /// was folded from.
    async fn write_removal(
        &self,
        record: &Record,
        reason: Reason,
        actor: Actor,
    ) -> Result<(), RemoveError> {
        let at = record.next_at(self.clock.now())?;
        let entry = Entry::new(
            record.document().clone(),
            at,
            actor,
            EntryKind::Removed(reason),
        )?;
        self.location.append(&entry).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Decoded, MediaType, Timestamp};

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn content_of(kinds: Vec<EntryKind>) -> Content {
        let items = kinds.into_iter().enumerate().map(|(i, kind)| {
            Decoded::Entry(
                Entry::new(
                    id(1),
                    Timestamp::from_unix_millis(i64::try_from(i).expect("fits")),
                    Actor::new("a").expect("valid actor"),
                    kind,
                )
                .expect("well formed"),
            )
        });
        Record::fold(id(1), items).content().clone()
    }

    fn added() -> EntryKind {
        EntryKind::Added(Addition::new(
            ByteSize::new(5),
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

    fn every_inspection() -> Vec<Inspected<Bytes, Version>> {
        vec![
            Inspected::Intact(Bytes::from_static(b"bytes")),
            Inspected::Corrupt {
                actual: id(7),
                held: Version::new(vec![1_u8]),
            },
            Inspected::Missing,
        ]
    }

    #[test]
    fn a_get_that_does_not_read_agrees_with_the_table() {
        // When the record does not say the bytes are stored, reading and judging
        // gives `NotStored` with the content for every observation, which is
        // what `get` answers without reading.
        let contents = [
            content_of(vec![]),
            content_of(vec![added(), removed()]),
            content_of(vec![removed()]),
            content_of(vec![added(), set_aside()]),
            content_of(vec![set_aside()]),
            content_of(vec![added(), set_aside(), removed()]),
        ];
        for content in contents {
            assert!(matches!(
                Expectation::of(&content),
                Expectation::NotExpected(_)
            ));
            for inspected in every_inspection() {
                let judged = ReadFinding::judge(inspected.clone(), &content);
                assert_eq!(
                    fetched(judged, &content),
                    Fetched::NotStored(content.clone()),
                    "{inspected:?} under {content:?}"
                );
            }
        }
    }

    #[test]
    fn the_table_of_get_for_a_stored_content() {
        let content = content_of(vec![added()]);
        let Content::Stored(addition) = &content else {
            panic!("unexpected {content:?}");
        };
        let answers: Vec<Fetched> = every_inspection()
            .into_iter()
            .map(|inspected| fetched(ReadFinding::judge(inspected, &content), &content))
            .collect();
        assert_eq!(
            answers,
            vec![
                Fetched::Bytes {
                    bytes: Bytes::from_static(b"bytes"),
                    added: addition.clone(),
                },
                Fetched::Corrupt(addition.clone()),
                Fetched::Missing(addition.clone()),
            ]
        );
    }
}
