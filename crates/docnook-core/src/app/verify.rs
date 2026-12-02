//! [`Library::verify`]: check every document of a location against what the
//! records say, and, when asked, set aside the bytes that do not match their
//! name. What it decides and in what order is in the [`app`](super) module doc.

use thiserror::Error;

use super::library::{InspectError, Library, inspect};
use super::port::{
    Clock, DigestError, Digester, Location, LocationError, SetAsideOutcome, Version,
};
use crate::domain::{
    Absence, Actor, Check, Completeness, Content, Corruption, DocumentId, Entry, EntryError,
    EntryKind, Finding, Inspected, Level, Measured, ReadFinding, Record, SizeFinding, TimeError,
    Timestamp,
};

/// Whether [`Library::verify`] sets aside the bytes it finds corrupt, and under
/// whose name it writes that down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetAside {
    /// Report only; move nothing.
    No,
    /// Set aside what a read proves does not match its name (rule 12 of the
    /// model), and write the entry under this actor.
    Yes(Actor),
}

/// What became of one attempt to set aside corrupt bytes.
///
/// The bytes are never deleted or changed, whichever of these it is.
#[derive(Debug)]
pub enum Attempt {
    /// The bytes were moved, and the entry saying so was written.
    Moved,
    /// The bytes were moved and the entry could not be written: they are under
    /// the name the location gave them when it set them aside, and the record
    /// is as it was. The next verify finds the document as missing, or as not
    /// stored, or, when no entry names it, does not list it at all; adding the
    /// right bytes brings it back.
    MovedUnrecorded(LocationError),
    /// The location took nothing off the name, and the name holds bytes of
    /// another version than the one that was read: they were written again
    /// since, and their content may be the same. No entry was written.
    Changed,
    /// The location took nothing off the name, and the name holds nothing.
    /// Whether another call took the bytes off first is not known. No entry
    /// was written.
    Gone,
    /// No attempt was made because the entry could not be made, and it is made
    /// before anything is moved. The bytes are under their name.
    NotTried(SetAsideError),
    /// The location failed while it set the bytes aside, so what happened to
    /// them is not known: they are under their name, or under the name of the
    /// set-aside, or under both (the location never leaves them in neither).
    /// The next verify says which: corrupt (under both, a verify that sets
    /// aside finishes the move), or missing or not stored, or, when no entry names the document, no line
    /// for it at all.
    Indeterminate(LocationError),
}

/// Why the entry of a set-aside could not be made, so that nothing was moved.
#[derive(Debug, Error)]
pub enum SetAsideError {
    /// No time after the entries already read can be made. Fix the clock, or
    /// the stored entry whose time is the largest a
    /// [`Timestamp`](crate::domain::Timestamp) holds.
    #[error(transparent)]
    Time(#[from] TimeError),
    /// The entry contradicts itself. The domain refuses such an entry, and the
    /// kind written here cannot be one, so this keeps that refusal from being
    /// dropped.
    #[error(transparent)]
    Entry(#[from] EntryError),
}

/// Why one document could not be checked. The check went on to the next one.
#[derive(Debug, Error)]
pub enum VerifyItemError {
    /// The location failed while the document's bytes or entries were read.
    /// The same call may succeed later.
    #[error(transparent)]
    Location(#[from] LocationError),
    /// The digest was not computed.
    #[error(transparent)]
    Digest(#[from] DigestError),
    /// The document's entries changed during the check, and again during the
    /// second try, so what was found says nothing about one record. Run verify
    /// again when writes to it have stopped.
    #[error("the document's entries kept changing while it was checked")]
    Changing,
}

impl From<InspectError> for VerifyItemError {
    fn from(error: InspectError) -> Self {
        match error {
            InspectError::Digest(error) => Self::Digest(error),
            InspectError::Location(error) => Self::Location(error),
        }
    }
}

/// [`Library::verify`] could not check at all.
#[derive(Debug, Error)]
pub enum VerifyError {
    /// The location could not list its documents, so there is nothing to
    /// check. A failure on one document does not end up here; it is the
    /// [`Line::Unchecked`] of that document.
    #[error(transparent)]
    Location(#[from] LocationError),
}

/// One document's line of a [`Report`].
///
/// A finding holds no bytes and nothing the location kept of them: what a
/// caller needs to act is in the line, and what it needs to read again it asks
/// the location for.
#[derive(Debug)]
pub enum Line {
    /// The document was checked and nothing was set aside.
    Found {
        /// The document.
        id: DocumentId,
        /// What the check found, by the kind of check that was made.
        finding: Finding<(), ()>,
        /// Whether the record the finding was judged against is partial.
        completeness: Completeness,
    },
    /// The document's bytes were corrupt and a set-aside was attempted.
    SetAsideTried {
        /// The document.
        id: DocumentId,
        /// What was found.
        corruption: Corruption<()>,
        /// Whether the record the finding was judged against is partial.
        completeness: Completeness,
        /// What became of the attempt.
        attempt: Attempt,
    },
    /// The document could not be checked.
    Unchecked {
        /// The document.
        id: DocumentId,
        /// Why.
        error: VerifyItemError,
    },
}

impl Line {
    /// The document the line is about.
    #[must_use]
    pub fn id(&self) -> &DocumentId {
        match self {
            Self::Found { id, .. }
            | Self::SetAsideTried { id, .. }
            | Self::Unchecked { id, .. } => id,
        }
    }
}

/// How many lines of a [`Report`] are of each kind. Every line is counted in
/// exactly one field, so [`Counts::total`] is the number of lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The record says stored and the check found the bytes as they should be.
    pub healthy: usize,
    /// A size check found a size other than the one recorded.
    pub size_mismatch: usize,
    /// There are bytes the record does not say are stored.
    pub unexpected: usize,
    /// The record says stored and there are no bytes.
    pub missing: usize,
    /// The record does not say stored and there are no bytes.
    pub not_stored: usize,
    /// Corrupt bytes, found and left where they are.
    pub corrupt: usize,
    /// Corrupt bytes for which a set-aside was attempted, whatever became of
    /// the attempt.
    pub set_aside_tried: usize,
    /// Documents that could not be checked.
    pub unchecked: usize,
}

impl Counts {
    /// The number of lines counted.
    #[must_use]
    pub fn total(&self) -> usize {
        self.healthy
            + self.size_mismatch
            + self.unexpected
            + self.missing
            + self.not_stored
            + self.corrupt
            + self.set_aside_tried
            + self.unchecked
    }
}

/// Whether a [`Report`] found something that needs a person's attention.
///
/// [`Report::verdict`] is the one place that decides it. A command's exit code and a
/// tool's answer read it; neither looks at the lines to decide again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Every line is as its record says, or a set-aside finished.
    Clean,
    /// Some line is not clean: see [`Report::verdict`] for which.
    NeedsAttention,
}

/// What [`Library::verify`] found: one line for each document the location
/// listed, in the order of their ids.
#[derive(Debug)]
pub struct Report {
    level: Level,
    lines: Vec<Line>,
}

/// Whether the check of a document found it as its record says, or as a removal leaves
/// it. Every finding is listed, so a variant that is added stops this from compiling
/// until it is decided.
fn finding_is_clean(finding: &Finding<(), ()>) -> bool {
    match finding {
        Finding::Read(ReadFinding::Healthy(())) | Finding::Size(SizeFinding::Healthy) => true,
        Finding::Read(ReadFinding::Unexpected(..)) | Finding::Size(SizeFinding::Unexpected(_)) => {
            false
        }
        Finding::Read(ReadFinding::Corrupt(_))
        | Finding::Size(SizeFinding::SizeMismatch { .. }) => false,
        Finding::Read(ReadFinding::Absent(absence))
        | Finding::Size(SizeFinding::Absent(absence)) => {
            match absence {
                Absence::Missing(_) => false,
                Absence::NotStored(content) => match content {
                    // A removal leaves an entry, so the document is listed and the
                    // record says what it is: nothing is wrong.
                    Content::Removed(_) => true,
                    // Moved out of the name's way, and not yet put right.
                    Content::SetAside(_) => false,
                    // The record has no bytes to say: an add that stopped midway.
                    Content::Absent => false,
                    // A pair that contradicts itself (stored, and not expected to be).
                    Content::Stored(_) => false,
                },
            }
        }
    }
}

/// Whether one line is clean.
fn line_is_clean(line: &Line) -> bool {
    match line {
        Line::Found {
            finding,
            completeness,
            ..
        } => {
            finding_is_clean(finding)
                && match completeness {
                    Completeness::Complete => true,
                    Completeness::Partial => false,
                }
        }
        Line::SetAsideTried { attempt, .. } => match attempt {
            Attempt::Moved => true,
            Attempt::MovedUnrecorded(_)
            | Attempt::Changed
            | Attempt::Gone
            | Attempt::NotTried(_)
            | Attempt::Indeterminate(_) => false,
        },
        Line::Unchecked { .. } => false,
    }
}

impl Report {
    /// The level that was run.
    #[must_use]
    pub fn level(&self) -> &Level {
        &self.level
    }

    /// The lines, one for each document, in the order of their ids.
    #[must_use]
    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    /// How many lines are of each kind.
    #[must_use]
    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for line in &self.lines {
            match line {
                Line::Found { finding, .. } => match finding {
                    Finding::Read(ReadFinding::Healthy(()))
                    | Finding::Size(SizeFinding::Healthy) => {
                        counts.healthy += 1;
                    }
                    Finding::Size(SizeFinding::SizeMismatch { .. }) => counts.size_mismatch += 1,
                    Finding::Read(ReadFinding::Unexpected(..))
                    | Finding::Size(SizeFinding::Unexpected(_)) => counts.unexpected += 1,
                    Finding::Read(ReadFinding::Corrupt(_)) => counts.corrupt += 1,
                    Finding::Read(ReadFinding::Absent(absence))
                    | Finding::Size(SizeFinding::Absent(absence)) => match absence {
                        Absence::Missing(_) => counts.missing += 1,
                        Absence::NotStored(_) => counts.not_stored += 1,
                    },
                },
                Line::SetAsideTried { .. } => counts.set_aside_tried += 1,
                Line::Unchecked { .. } => counts.unchecked += 1,
            }
        }
        counts
    }

    /// Whether anything in the report needs attention.
    ///
    /// [`Verdict::Clean`] only when every line is one of these:
    ///
    /// - a [`Line::Found`] whose completeness is [`Completeness::Complete`] and
    ///   whose finding is healthy, or is that the document is not stored because it
    ///   was removed (a removal leaves an entry, so a removed document is always
    ///   listed and is as its record says);
    /// - a [`Line::SetAsideTried`] whose attempt is [`Attempt::Moved`].
    ///
    /// Everything else is [`Verdict::NeedsAttention`]: bytes the record does not say
    /// are stored, corrupt bytes, a size that differs, bytes that are missing, a
    /// document whose record says no bytes are stored (an add that stopped midway,
    /// or bytes that were set aside and not yet replaced), a record that is
    /// partial, a document that could not be checked, and a set-aside that did not
    /// finish. A report with no line is clean.
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        if self.lines.iter().all(line_is_clean) {
            Verdict::Clean
        } else {
            Verdict::NeedsAttention
        }
    }
}

/// What one observation of a document found, by the kind of check made.
enum Observed {
    Read(Inspected<bytes::Bytes, Version>),
    Size(Measured),
}

impl<L: Location, C: Clock, D: Digester> Library<L, C, D> {
    /// Checks every document the location lists against what its record says,
    /// at `level`, and returns a line for each. With [`SetAside::Yes`] it also
    /// sets aside the bytes a read proved corrupt (rule 12 of the model).
    ///
    /// Only a failure to list the documents ends the call. A document whose
    /// bytes or entries cannot be read, or whose entries will not hold still,
    /// is a [`Line::Unchecked`] and the check goes on.
    ///
    /// # Errors
    ///
    /// See [`VerifyError`].
    pub async fn verify(&self, level: Level, set_aside: SetAside) -> Result<Report, VerifyError> {
        // One reading of the clock for the whole call. Each document set aside
        // asks `Record::next_at` for its own time with it.
        let now = self.clock.now();
        let documents = self.list().await?;
        let mut lines = Vec::with_capacity(documents.len());
        for id in documents {
            lines.push(self.verify_document(&level, &set_aside, &now, id).await);
        }
        Ok(Report { level, lines })
    }

    /// The line of one document.
    async fn verify_document(
        &self,
        level: &Level,
        set_aside: &SetAside,
        now: &Timestamp,
        id: DocumentId,
    ) -> Line {
        let (observed, record) = match self.observe(level, &id).await {
            Ok(found) => found,
            Err(error) => return Line::Unchecked { id, error },
        };
        let completeness = record.completeness();
        match observed {
            Observed::Size(measured) => Line::Found {
                id,
                finding: Finding::Size(SizeFinding::judge(measured, record.content())),
                completeness,
            },
            Observed::Read(inspected) => match ReadFinding::judge(inspected, record.content()) {
                ReadFinding::Corrupt(corruption) => match set_aside {
                    SetAside::Yes(actor) => {
                        let (corruption, held) = corruption.split();
                        let attempt = self
                            .try_set_aside(&record, &id, corruption.actual(), &held, actor, now)
                            .await;
                        Line::SetAsideTried {
                            id,
                            corruption,
                            completeness,
                            attempt,
                        }
                    }
                    SetAside::No => Line::Found {
                        id,
                        finding: Finding::Read(ReadFinding::Corrupt(corruption.forget())),
                        completeness,
                    },
                },
                finding => Line::Found {
                    id,
                    finding: Finding::Read(finding.forget()),
                    completeness,
                },
            },
        }
    }

    /// Observes one document, and returns what was seen with the record that
    /// stood while it was seen.
    ///
    /// The record is read before and after the observation. When the two
    /// differ, the observation is made once more against the record that was
    /// just read; when they differ again the document is not checked.
    async fn observe(
        &self,
        level: &Level,
        id: &DocumentId,
    ) -> Result<(Observed, Record), VerifyItemError> {
        let mut before = self.record(id).await?;
        for _ in 0..2 {
            let observed = match level.check(id) {
                Check::Read => Observed::Read(inspect(&self.location, &self.digester, id).await?),
                Check::Size => Observed::Size(match self.location.size(id).await? {
                    Some(size) => Measured::Size(size),
                    None => Measured::Missing,
                }),
            };
            let after = self.record(id).await?;
            if before == after {
                return Ok((observed, after));
            }
            before = after;
        }
        Err(VerifyItemError::Changing)
    }

    /// Sets the bytes of `id` aside if they still have the version `held` that
    /// was read, and writes the entry that says so.
    ///
    /// The entry is made first, so that nothing is moved when it cannot be; the
    /// bytes are set aside next, with the version that was read, and the
    /// location takes off only bytes of the content that was read
    /// ([`Location::set_aside`], S1); and the entry is written only when the
    /// location says [`SetAsideOutcome::Moved`] (S3), so it states only what
    /// happened. After `Changed` or `Gone` the name does not hold the bytes
    /// that were read (S4, S6).
    async fn try_set_aside(
        &self,
        record: &Record,
        id: &DocumentId,
        actual: &DocumentId,
        held: &Version,
        actor: &Actor,
        now: &Timestamp,
    ) -> Attempt {
        let entry = match record
            .next_at(now.clone())
            .map_err(SetAsideError::from)
            .and_then(|at| {
                Entry::new(
                    id.clone(),
                    at,
                    actor.clone(),
                    EntryKind::SetAside {
                        actual: actual.clone(),
                    },
                )
                .map_err(SetAsideError::from)
            }) {
            Ok(entry) => entry,
            Err(error) => return Attempt::NotTried(error),
        };
        match self.location.set_aside(id, held).await {
            Err(error) => Attempt::Indeterminate(error),
            Ok(SetAsideOutcome::Changed) => Attempt::Changed,
            Ok(SetAsideOutcome::Gone) => Attempt::Gone,
            Ok(SetAsideOutcome::Moved) => match self.location.append(&entry).await {
                Ok(()) => Attempt::Moved,
                Err(error) => Attempt::MovedUnrecorded(error),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    //! `Report::verdict`: every line, every finding, every absence, every attempt and
    //! both completenesses, one report each.

    use super::*;
    use crate::app::LocationErrorKind;
    use crate::domain::{
        Addition, ByteSize, Decoded, EntryKind, Expectation, MediaType, Reason, TimeError,
        Timestamp, Unexpected,
    };

    fn id(n: u8) -> DocumentId {
        DocumentId::from_bytes([n; 32])
    }

    fn actor() -> Actor {
        Actor::new("tester").expect("a valid actor")
    }

    fn entry(ms: i64, kind: EntryKind) -> Decoded {
        Decoded::Entry(
            Entry::new(id(1), Timestamp::from_unix_millis(ms), actor(), kind)
                .expect("a well formed entry"),
        )
    }

    fn added() -> Decoded {
        entry(
            1,
            EntryKind::Added(Addition::new(
                ByteSize::new(3),
                MediaType::new("text/plain").expect("a valid media type"),
                None,
            )),
        )
    }

    /// The content a record has after these entries.
    fn content_of(entries: Vec<Decoded>) -> Content {
        Record::fold(id(1), entries).content().clone()
    }

    fn stored() -> Content {
        content_of(vec![added()])
    }

    fn removed() -> Content {
        content_of(vec![
            added(),
            entry(
                2,
                EntryKind::Removed(Reason::new("not needed").expect("a valid reason")),
            ),
        ])
    }

    fn set_aside() -> Content {
        content_of(vec![
            added(),
            entry(2, EntryKind::SetAside { actual: id(2) }),
        ])
    }

    fn found(finding: Finding<(), ()>, completeness: Completeness) -> Line {
        Line::Found {
            id: id(1),
            finding,
            completeness,
        }
    }

    fn read(finding: ReadFinding<(), ()>) -> Finding<(), ()> {
        Finding::Read(finding)
    }

    fn corrupt() -> ReadFinding<(), ()> {
        ReadFinding::judge(
            Inspected::Corrupt {
                actual: id(2),
                held: (),
            },
            &stored(),
        )
    }

    fn missing() -> Absence {
        Expectation::of(&stored()).absence()
    }

    fn tried(attempt: Attempt) -> Line {
        let Finding::Read(ReadFinding::Corrupt(corruption)) = read(corrupt()) else {
            unreachable!("`corrupt` makes a corrupt finding")
        };
        Line::SetAsideTried {
            id: id(1),
            corruption,
            completeness: Completeness::Complete,
            attempt,
        }
    }

    fn report(lines: Vec<Line>) -> Report {
        Report {
            level: Level::Content,
            lines,
        }
    }

    fn location_error() -> crate::app::LocationError {
        crate::app::LocationError::new(LocationErrorKind::Other, "a failure of a place")
    }

    /// One line of every kind, with the verdict of a report that has only it.
    fn table() -> Vec<(&'static str, Line, Verdict)> {
        use Verdict::{Clean, NeedsAttention};
        let complete = Completeness::Complete;
        let partial = Completeness::Partial;
        vec![
            (
                "read, healthy",
                found(read(ReadFinding::Healthy(())), complete.clone()),
                Clean,
            ),
            (
                "size, healthy",
                found(Finding::Size(SizeFinding::Healthy), complete.clone()),
                Clean,
            ),
            (
                "read, healthy, partial record",
                found(read(ReadFinding::Healthy(())), partial.clone()),
                NeedsAttention,
            ),
            (
                "size, healthy, partial record",
                found(Finding::Size(SizeFinding::Healthy), partial.clone()),
                NeedsAttention,
            ),
            (
                "read, unexpected, unrecorded",
                found(
                    read(ReadFinding::Unexpected(Unexpected::Unrecorded, ())),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            (
                "size, unexpected",
                found(
                    Finding::Size(SizeFinding::Unexpected(Unexpected::Unrecorded)),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            (
                "read, corrupt",
                found(read(corrupt()), complete.clone()),
                NeedsAttention,
            ),
            (
                "size, size mismatch",
                found(
                    Finding::Size(match Expectation::of(&stored()).when_found() {
                        crate::domain::Presence::Expected(recorded) => SizeFinding::SizeMismatch {
                            stored: ByteSize::new(9),
                            recorded,
                        },
                        crate::domain::Presence::Unexpected(_) => {
                            unreachable!("a stored content is expected")
                        }
                    }),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            (
                "read, absent, missing",
                found(read(ReadFinding::Absent(missing())), complete.clone()),
                NeedsAttention,
            ),
            (
                "size, absent, missing",
                found(
                    Finding::Size(SizeFinding::Absent(missing())),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            (
                "read, absent, not stored, removed",
                found(
                    read(ReadFinding::Absent(Absence::NotStored(removed()))),
                    complete.clone(),
                ),
                Clean,
            ),
            (
                "size, absent, not stored, removed",
                found(
                    Finding::Size(SizeFinding::Absent(Absence::NotStored(removed()))),
                    complete.clone(),
                ),
                Clean,
            ),
            (
                "read, absent, not stored, removed, partial record",
                found(
                    read(ReadFinding::Absent(Absence::NotStored(removed()))),
                    partial.clone(),
                ),
                NeedsAttention,
            ),
            (
                "read, absent, not stored, set aside",
                found(
                    read(ReadFinding::Absent(Absence::NotStored(set_aside()))),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            (
                "read, absent, not stored, absent",
                found(
                    read(ReadFinding::Absent(Absence::NotStored(Content::Absent))),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            (
                "read, absent, not stored, stored (a pair that contradicts itself)",
                found(
                    read(ReadFinding::Absent(Absence::NotStored(stored()))),
                    complete.clone(),
                ),
                NeedsAttention,
            ),
            ("set aside tried, moved", tried(Attempt::Moved), Clean),
            (
                "set aside tried, moved and not recorded",
                tried(Attempt::MovedUnrecorded(location_error())),
                NeedsAttention,
            ),
            (
                "set aside tried, changed",
                tried(Attempt::Changed),
                NeedsAttention,
            ),
            (
                "set aside tried, gone",
                tried(Attempt::Gone),
                NeedsAttention,
            ),
            (
                "set aside tried, not tried",
                tried(Attempt::NotTried(SetAsideError::Time(
                    TimeError::Exhausted {
                        last: Timestamp::from_unix_millis(0),
                    },
                ))),
                NeedsAttention,
            ),
            (
                "set aside tried, indeterminate",
                tried(Attempt::Indeterminate(location_error())),
                NeedsAttention,
            ),
            (
                "unchecked, the place failed",
                Line::Unchecked {
                    id: id(1),
                    error: VerifyItemError::Location(location_error()),
                },
                NeedsAttention,
            ),
            (
                "unchecked, the entries kept changing",
                Line::Unchecked {
                    id: id(1),
                    error: VerifyItemError::Changing,
                },
                NeedsAttention,
            ),
        ]
    }

    #[test]
    fn a_report_of_one_line_has_the_verdict_of_the_line() {
        for (name, line, expected) in table() {
            assert_eq!(report(vec![line]).verdict(), expected, "{name}");
        }
    }

    #[test]
    fn a_report_with_no_line_is_clean() {
        assert_eq!(report(Vec::new()).verdict(), Verdict::Clean);
    }

    /// Lines that are clean, each of a different kind.
    fn clean_lines() -> Vec<Line> {
        vec![
            found(read(ReadFinding::Healthy(())), Completeness::Complete),
            found(
                read(ReadFinding::Absent(Absence::NotStored(removed()))),
                Completeness::Complete,
            ),
            tried(Attempt::Moved),
        ]
    }

    #[test]
    fn one_line_that_needs_attention_makes_the_report_need_it() {
        assert_eq!(report(clean_lines()).verdict(), Verdict::Clean);
        let mut lines = clean_lines();
        lines.push(Line::Unchecked {
            id: id(2),
            error: VerifyItemError::Changing,
        });
        assert_eq!(report(lines).verdict(), Verdict::NeedsAttention);
    }
}
