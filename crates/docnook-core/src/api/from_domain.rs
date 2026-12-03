//! Domain to shape: the one place that says what a domain value looks like in
//! JSON. Every `match` here lists every variant, so a variant added to the
//! domain stops this module compiling until the shape says what to do with it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::dto::{
    AddedDto, AdditionDto, AttemptDto, BytesWriteDto, CheckDto, CompletenessDto, ConflictDto,
    ContentDto, CorruptionDto, CountsDto, EntryDto, EntryKindDto, ErrorCodeDto, ErrorDto,
    FetchedDto, FindingDto, ItemErrorDto, LevelDto, LineDto, ListDto, LocationKindDto, NextDto,
    NotTriedDto, OriginDto, RecordDto, RecordedDto, RemovalDto, RemovedDto, ReportDto,
    SetAsideNoteDto, SummariesDto, SummaryDto, UnexpectedDto, UnknownDto, UnreadableDto,
    VerdictDto, WhyDto, WroteDto,
};
use crate::app::{
    Added, Attempt, BytesWrite, Counts, Fetched, Line, LocationErrorKind, Next, Page, Removed,
    Report, SetAsideError, Verdict, VerifyItemError, Wrote,
};
use crate::domain::{
    Absence, Addition, Completeness, Conflict, Content, Corruption, DocumentId, Entry, EntryKind,
    Finding, Level, Origin, ReadFinding, Record, Recorded, Removal, SetAsideNote, SizeFinding,
    Unexpected, UnreadableWhy,
};

fn recorded<T, U>(fact: &Recorded<T>, value: impl FnOnce(&T) -> U) -> RecordedDto<U> {
    RecordedDto {
        at: fact.at().unix_millis(),
        actor: fact.actor().as_str().to_owned(),
        value: value(fact.value()),
    }
}

/// An addition.
#[must_use]
pub fn addition(addition: &Addition) -> AdditionDto {
    AdditionDto {
        size: addition.size().get(),
        media_type: addition.media_type().as_str().to_owned(),
        file_name: addition.file_name().map(|name| name.as_str().to_owned()),
    }
}

fn recorded_addition(fact: &Recorded<Addition>) -> RecordedDto<AdditionDto> {
    recorded(fact, addition)
}

/// An origin.
#[must_use]
pub fn origin(origin: &Origin) -> OriginDto {
    match origin {
        Origin::ByHand => OriginDto::ByHand,
        Origin::Fetched { url, retrieved_at } => OriginDto::Fetched {
            url: url.as_str().to_owned(),
            retrieved_at: retrieved_at.unix_millis(),
        },
        Origin::Derived { from, tool } => OriginDto::Derived {
            from: from.to_string(),
            tool: tool.name().to_owned(),
            version: tool.version().to_owned(),
        },
    }
}

fn removal(removal: &Removal) -> RemovalDto {
    RemovalDto {
        removal: recorded(removal.removal(), |reason| reason.as_str().to_owned()),
        was: removal.was().map(recorded_addition),
    }
}

fn set_aside_note(note: &SetAsideNote) -> SetAsideNoteDto {
    SetAsideNoteDto {
        set_aside: recorded(note.set_aside(), DocumentId::to_string),
        was: note.was().map(recorded_addition),
    }
}

/// The state of a document's bytes.
#[must_use]
pub fn content(content: &Content) -> ContentDto {
    match content {
        Content::Absent => ContentDto::Absent,
        Content::Stored(added) => ContentDto::Stored(recorded_addition(added)),
        Content::Removed(gone) => ContentDto::Removed(removal(gone)),
        Content::SetAside(note) => ContentDto::SetAside(set_aside_note(note)),
    }
}

/// What an entry states. The payload of an entry of an unknown kind is base64.
#[must_use]
pub fn entry_kind(kind: &EntryKind) -> EntryKindDto {
    match kind {
        EntryKind::Added(added) => EntryKindDto::Added {
            addition: addition(added),
        },
        EntryKind::Origin(found) => EntryKindDto::Origin {
            origin: origin(found),
        },
        EntryKind::LinkAdded(uri) => EntryKindDto::LinkAdded {
            uri: uri.as_str().to_owned(),
        },
        EntryKind::LinkRemoved(uri) => EntryKindDto::LinkRemoved {
            uri: uri.as_str().to_owned(),
        },
        EntryKind::Removed(reason) => EntryKindDto::Removed {
            reason: reason.as_str().to_owned(),
        },
        EntryKind::SetAside { actual } => EntryKindDto::SetAside {
            actual: actual.to_string(),
        },
        EntryKind::Unknown { kind, payload } => EntryKindDto::Unknown {
            name: kind.as_str().to_owned(),
            payload: STANDARD.encode(payload),
        },
    }
}

/// An entry.
#[must_use]
pub fn entry(entry: &Entry) -> EntryDto {
    EntryDto {
        document: entry.document().to_string(),
        at: entry.at().unix_millis(),
        actor: entry.actor().as_str().to_owned(),
        kind: entry_kind(entry.kind()),
    }
}

fn conflict(conflict: &Conflict) -> ConflictDto {
    match conflict {
        Conflict::Foreign(found) => ConflictDto::Foreign {
            entry: entry(found),
        },
        Conflict::SizeDisagrees {
            first,
            entry: found,
        } => ConflictDto::SizeDisagrees {
            first: first.get(),
            entry: entry(found),
        },
    }
}

fn completeness(completeness: &Completeness) -> CompletenessDto {
    match completeness {
        Completeness::Complete => CompletenessDto::Complete,
        Completeness::Partial => CompletenessDto::Partial,
    }
}

/// The text of an entry of an unknown kind, which is the kind name and the payload
/// exactly as stored.
fn unknown(entry: &Entry) -> Option<UnknownDto> {
    match entry.kind() {
        EntryKind::Unknown { kind, payload } => Some(UnknownDto {
            at: entry.at().unix_millis(),
            actor: entry.actor().as_str().to_owned(),
            kind: kind.as_str().to_owned(),
            payload: STANDARD.encode(payload),
        }),
        EntryKind::Added(_)
        | EntryKind::Origin(_)
        | EntryKind::LinkAdded(_)
        | EntryKind::LinkRemoved(_)
        | EntryKind::Removed(_)
        | EntryKind::SetAside { .. } => None,
    }
}

/// Which family of reason made an item unreadable.
#[must_use]
pub fn why(why: &UnreadableWhy) -> WhyDto {
    match why {
        UnreadableWhy::Undecodable => WhyDto::Undecodable,
        UnreadableWhy::Id(_) => WhyDto::Id,
        UnreadableWhy::Value(_) => WhyDto::Value,
        UnreadableWhy::Entry(_) => WhyDto::Entry,
    }
}

/// A record, with the entries of an unknown kind and the unreadable items it
/// could not read, kept as stored.
#[must_use]
pub fn record(record: &Record) -> RecordDto {
    RecordDto {
        document: record.document().to_string(),
        content: content(record.content()),
        additions: record.additions().iter().map(recorded_addition).collect(),
        removals: record
            .removals()
            .iter()
            .map(|fact| recorded(fact, |reason| reason.as_str().to_owned()))
            .collect(),
        set_asides: record
            .set_asides()
            .iter()
            .map(|fact| recorded(fact, DocumentId::to_string))
            .collect(),
        origins: record
            .origins()
            .iter()
            .map(|fact| recorded(fact, origin))
            .collect(),
        links: record
            .links()
            .iter()
            .map(|uri| uri.as_str().to_owned())
            .collect(),
        conflicts: record.conflicts().iter().map(conflict).collect(),
        completeness: completeness(&record.completeness()),
        last_at: record.last_at().map(crate::domain::Timestamp::unix_millis),
        unknown: record.unknown().iter().filter_map(unknown).collect(),
        unreadable: unreadable_items(record),
    }
}

fn unreadable_items(record: &Record) -> Vec<UnreadableDto> {
    record
        .unreadable()
        .iter()
        .map(|item| UnreadableDto {
            raw: STANDARD.encode(item.raw()),
            why: why(item.why()),
        })
        .collect()
}

/// What a list shows of one record: the same mapping of the content, the conflicts,
/// the completeness, the entries of an unknown kind and the unreadable items as in
/// [`record`].
#[must_use]
pub fn summary(record: &Record) -> SummaryDto {
    SummaryDto {
        document: record.document().to_string(),
        content: content(record.content()),
        conflicts: record.conflicts().iter().map(conflict).collect(),
        completeness: completeness(&record.completeness()),
        last_at: record.last_at().map(crate::domain::Timestamp::unix_millis),
        unknown: record.unknown().iter().filter_map(unknown).collect(),
        unreadable: unreadable_items(record),
    }
}

/// A page of summaries.
#[must_use]
pub fn summaries(page: &Page) -> SummariesDto {
    SummariesDto {
        summaries: page.records().iter().map(summary).collect(),
        next: match page.next() {
            Next::End => NextDto::End,
            Next::After(id) => NextDto::After {
                document: id.to_string(),
            },
        },
    }
}

/// What an add did.
#[must_use]
pub fn added(added: &Added) -> AddedDto {
    AddedDto {
        record: record(added.record()),
        bytes: match added.bytes() {
            BytesWrite::Written => BytesWriteDto::Written,
            BytesWrite::AlreadyIntact => BytesWriteDto::AlreadyIntact,
        },
        wrote: match added.wrote() {
            Wrote::AdditionAndOrigin => WroteDto::AdditionAndOrigin,
            Wrote::OriginOnly => WroteDto::OriginOnly,
        },
    }
}

/// What a get found, without the bytes.
#[must_use]
pub fn fetched(fetched: &Fetched) -> FetchedDto {
    match fetched {
        Fetched::Bytes { bytes, added } => FetchedDto::Bytes {
            size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            added: recorded_addition(added),
        },
        Fetched::NotStored(found) => FetchedDto::NotStored {
            content: content(found),
        },
        Fetched::Missing(added) => FetchedDto::Missing {
            added: recorded_addition(added),
        },
        Fetched::Corrupt(added) => FetchedDto::Corrupt {
            added: recorded_addition(added),
        },
    }
}

/// What a remove did.
#[must_use]
pub fn removed(removed: &Removed) -> RemovedDto {
    match removed {
        Removed::Removed(found) => RemovedDto::Removed {
            record: record(found),
        },
        Removed::Completed(found) => RemovedDto::Completed {
            record: record(found),
        },
        Removed::NothingToRemove(found) => RemovedDto::NothingToRemove {
            record: record(found),
        },
    }
}

/// A level.
#[must_use]
pub fn level(level: &Level) -> LevelDto {
    match level {
        Level::Exists => LevelDto::Exists,
        Level::Content => LevelDto::Content,
        Level::Sample(sample) => LevelDto::Sample {
            part: sample.part(),
            of: sample.of(),
        },
    }
}

fn location_kind(kind: LocationErrorKind) -> LocationKindDto {
    match kind {
        LocationErrorKind::Unavailable => LocationKindDto::Unavailable,
        LocationErrorKind::Denied => LocationKindDto::Denied,
        LocationErrorKind::Other => LocationKindDto::Other,
    }
}

fn corruption(found: &Corruption<()>) -> CorruptionDto {
    CorruptionDto {
        actual: found.actual().to_string(),
        was: content(found.was()),
    }
}

fn unexpected(why: &Unexpected) -> UnexpectedDto {
    match why {
        Unexpected::UnfinishedRemoval(gone) => UnexpectedDto::UnfinishedRemoval(removal(gone)),
        Unexpected::Unrecorded => UnexpectedDto::Unrecorded,
    }
}

fn absence(absence: &Absence) -> FindingDto {
    match absence {
        Absence::Missing(added) => FindingDto::Missing {
            added: recorded_addition(added),
        },
        Absence::NotStored(found) => FindingDto::NotStored {
            content: content(found),
        },
    }
}

fn finding(finding: &Finding<(), ()>) -> (CheckDto, FindingDto) {
    match finding {
        Finding::Read(read) => (
            CheckDto::Read,
            match read {
                ReadFinding::Healthy(()) => FindingDto::Healthy,
                ReadFinding::Unexpected(why, ()) => FindingDto::Unexpected {
                    why: unexpected(why),
                },
                ReadFinding::Corrupt(found) => FindingDto::Corrupt {
                    corruption: corruption(found),
                },
                ReadFinding::Absent(gone) => absence(gone),
            },
        ),
        Finding::Size(size) => (
            CheckDto::Size,
            match size {
                SizeFinding::Healthy => FindingDto::Healthy,
                SizeFinding::SizeMismatch { stored, recorded } => FindingDto::SizeMismatch {
                    stored: stored.get(),
                    recorded: recorded_addition(recorded),
                },
                SizeFinding::Unexpected(why) => FindingDto::Unexpected {
                    why: unexpected(why),
                },
                SizeFinding::Absent(gone) => absence(gone),
            },
        ),
    }
}

fn attempt(attempt: &Attempt) -> AttemptDto {
    match attempt {
        Attempt::Moved => AttemptDto::Moved,
        Attempt::MovedUnrecorded(error) => AttemptDto::MovedUnrecorded {
            error: location_kind(error.kind()),
        },
        Attempt::Changed => AttemptDto::Changed,
        Attempt::Gone => AttemptDto::Gone,
        Attempt::NotTried(why) => AttemptDto::NotTried {
            why: match why {
                SetAsideError::Time(_) => NotTriedDto::TimeExhausted,
                SetAsideError::Entry(_) => NotTriedDto::Entry,
            },
        },
        Attempt::Indeterminate(error) => AttemptDto::Indeterminate {
            error: location_kind(error.kind()),
        },
    }
}

fn line(line: &Line) -> LineDto {
    match line {
        Line::Found {
            id,
            finding: found,
            completeness: how_complete,
        } => {
            let (check, finding) = finding(found);
            LineDto::Found {
                id: id.to_string(),
                check,
                finding,
                completeness: completeness(how_complete),
            }
        }
        Line::SetAsideTried {
            id,
            corruption: found,
            completeness: how_complete,
            attempt: tried,
        } => LineDto::SetAsideTried {
            id: id.to_string(),
            corruption: corruption(found),
            completeness: completeness(how_complete),
            attempt: attempt(tried),
        },
        Line::Unchecked { id, error } => LineDto::Unchecked {
            id: id.to_string(),
            error: match error {
                VerifyItemError::Location(error) => ItemErrorDto::Location {
                    error: location_kind(error.kind()),
                },
                VerifyItemError::Digest(_) => ItemErrorDto::Digest,
                VerifyItemError::Changing => ItemErrorDto::Changing,
            },
        },
    }
}

fn count(number: usize) -> u64 {
    u64::try_from(number).unwrap_or(u64::MAX)
}

fn counts(counts: &Counts) -> CountsDto {
    CountsDto {
        healthy: count(counts.healthy),
        size_mismatch: count(counts.size_mismatch),
        unexpected: count(counts.unexpected),
        missing: count(counts.missing),
        not_stored: count(counts.not_stored),
        corrupt: count(counts.corrupt),
        set_aside_tried: count(counts.set_aside_tried),
        unchecked: count(counts.unchecked),
        total: count(counts.total()),
    }
}

/// Whether a verify found something that needs attention.
#[must_use]
pub fn verdict(verdict: Verdict) -> VerdictDto {
    match verdict {
        Verdict::Clean => VerdictDto::Clean,
        Verdict::NeedsAttention => VerdictDto::NeedsAttention,
    }
}

/// What a verify found.
#[must_use]
pub fn report(report: &Report) -> ReportDto {
    ReportDto {
        level: level(report.level()),
        lines: report.lines().iter().map(line).collect(),
        counts: counts(&report.counts()),
        verdict: verdict(report.verdict()),
    }
}

/// The documents of a space.
#[must_use]
pub fn list(documents: &[DocumentId]) -> ListDto {
    ListDto {
        documents: documents.iter().map(ToString::to_string).collect(),
    }
}

/// An error for a client to read: the code is written by its name
/// ([`ErrorCodeDto::as_str`]), and the sentence is the caller's.
#[must_use]
pub fn error(code: ErrorCodeDto, message: &str) -> ErrorDto {
    ErrorDto {
        code: code.as_str().to_owned(),
        message: message.to_owned(),
    }
}
