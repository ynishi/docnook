//! The use cases of `Library`, run over a `MemoryLocation` with a clock whose
//! readings the test chooses. Failures are injected by a type of this file that
//! wraps the location, so the adapter carries no method that exists only to
//! break it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use bytes::Bytes;
use docnook_core::app::{
    AddError, Added, Attempt, BytesWrite, Clock, Created, DigestError, Digester, Fetched, Library,
    Line, LinkError, Location, LocationError, LocationErrorKind, Next, Page, PageSize, RemoveError,
    Removed, Report, SetAside, SetAsideError, SetAsideOutcome, Start, Stored, Upload, VerifyError,
    VerifyItemError, Version, Wrote,
};
use docnook_core::domain::{
    Absence, Actor, Addition, ByteSize, Check, Completeness, Conflict, Content, Corruption,
    Decoded, DocumentId, Entry, EntryError, EntryKind, FileName, Finding, Level, MediaType, Origin,
    ReadFinding, Reason, Record, Sample, SetAsideNote, SizeFinding, TimeError, Timestamp, Tool,
    Unexpected, Unreadable, UnreadableWhy, Uri,
};
use docnook_core::infra::{BlockingDigester, MemoryLocation};

/// The bytes of a get that answered with bytes; anything else fails the test.
fn bytes_of(fetched: Fetched) -> Bytes {
    match fetched {
        Fetched::Bytes { bytes, .. } => bytes,
        other => panic!("not bytes: {other:?}"),
    }
}

// ---- a clock the test chooses ----

/// Reads `start`, `start + step`, `start + 2 * step`, and so on.
struct SteppedClock {
    next: AtomicI64,
    step: i64,
}

impl SteppedClock {
    fn new(start: i64, step: i64) -> Self {
        Self {
            next: AtomicI64::new(start),
            step,
        }
    }
}

impl Clock for SteppedClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_millis(self.next.fetch_add(self.step, Ordering::SeqCst))
    }
}

// ---- a location that wraps the memory one and breaks on request ----

#[derive(Default)]
struct Faults {
    /// After `create_bytes` has been called, `bytes` answers with these instead
    /// of what is stored.
    read_back_lie: Option<Bytes>,
    /// `create_bytes` stores the bytes and says `AlreadyExists`, as when a
    /// concurrent add wrote them between the check and the write.
    lose_the_race: bool,
    /// `entries` also returns these items.
    extra_items: Vec<Decoded>,
    /// While set, `delete_bytes` fails.
    fail_delete: Arc<AtomicBool>,
    /// `bytes` and `size` fail for this id.
    fail_observing: Option<DocumentId>,
    /// While set, `documents` fails.
    fail_documents: Arc<AtomicBool>,
    /// While set, `set_aside` fails before it does anything.
    fail_set_aside: Arc<AtomicBool>,
    /// While set, `append` fails.
    fail_append: Arc<AtomicBool>,
    /// Just before `set_aside` moves anything, the bytes under the id are
    /// deleted and these are written: a concurrent write after the read.
    rewrite_before_set_aside: Option<Bytes>,
    /// Just before `set_aside` moves anything, the bytes under the id are
    /// deleted: a concurrent remove after the read.
    delete_before_set_aside: bool,
    /// For this many calls of `bytes` or `size`, an entry is appended to the
    /// document first: it changes while it is being checked.
    churn: Arc<AtomicUsize>,
    /// `entries` fails for this id.
    fail_entries: Option<DocumentId>,
    /// Counts the calls of `documents`.
    documents_calls: Arc<AtomicUsize>,
    /// Counts the calls of `entries`.
    entries_calls: Arc<AtomicUsize>,
}

struct TestLocation {
    inner: Arc<MemoryLocation>,
    faults: Faults,
    created: AtomicBool,
}

impl Location for TestLocation {
    async fn create_bytes(&self, id: &DocumentId, bytes: Bytes) -> Result<Created, LocationError> {
        self.created.store(true, Ordering::SeqCst);
        let created = self.inner.create_bytes(id, bytes).await?;
        if self.faults.lose_the_race {
            Ok(Created::AlreadyExists)
        } else {
            Ok(created)
        }
    }

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Stored>, LocationError> {
        self.observing(id).await?;
        let stored = self.inner.bytes(id).await?;
        match &self.faults.read_back_lie {
            Some(lie) if self.created.load(Ordering::SeqCst) => {
                Ok(stored.map(|stored| Stored::new(lie.clone(), stored.version().clone())))
            }
            _ => Ok(stored),
        }
    }

    async fn size(&self, id: &DocumentId) -> Result<Option<ByteSize>, LocationError> {
        self.observing(id).await?;
        self.inner.size(id).await
    }

    async fn set_aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<SetAsideOutcome, LocationError> {
        if self.faults.fail_set_aside.load(Ordering::SeqCst) {
            return Err(LocationError::new(
                LocationErrorKind::Unavailable,
                "the set-aside failed",
            ));
        }
        if let Some(bytes) = &self.faults.rewrite_before_set_aside {
            self.inner.delete_bytes(id).await?;
            self.inner.create_bytes(id, bytes.clone()).await?;
        }
        if self.faults.delete_before_set_aside {
            self.inner.delete_bytes(id).await?;
        }
        self.inner.set_aside(id, version).await
    }

    async fn delete_bytes(&self, id: &DocumentId) -> Result<(), LocationError> {
        if self.faults.fail_delete.load(Ordering::SeqCst) {
            return Err(LocationError::new(
                LocationErrorKind::Unavailable,
                "the delete failed",
            ));
        }
        self.inner.delete_bytes(id).await
    }

    async fn append(&self, entry: &Entry) -> Result<(), LocationError> {
        if self.faults.fail_append.load(Ordering::SeqCst) {
            return Err(LocationError::new(
                LocationErrorKind::Unavailable,
                "the append failed",
            ));
        }
        self.inner.append(entry).await
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        self.faults.entries_calls.fetch_add(1, Ordering::SeqCst);
        if self.faults.fail_entries.as_ref() == Some(id) {
            return Err(LocationError::new(
                LocationErrorKind::Unavailable,
                "the entries failed",
            ));
        }
        let mut items = self.inner.entries(id).await?;
        items.extend(self.faults.extra_items.iter().cloned());
        Ok(items)
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        self.faults.documents_calls.fetch_add(1, Ordering::SeqCst);
        if self.faults.fail_documents.load(Ordering::SeqCst) {
            return Err(LocationError::new(
                LocationErrorKind::Unavailable,
                "the listing failed",
            ));
        }
        self.inner.documents().await
    }
}

impl TestLocation {
    /// What happens when the bytes or the size of `id` are looked at: a failure
    /// for the document that is set to fail, and a change of its entries while
    /// churn is set.
    async fn observing(&self, id: &DocumentId) -> Result<(), LocationError> {
        if self.faults.fail_observing.as_ref() == Some(id) {
            return Err(LocationError::new(
                LocationErrorKind::Unavailable,
                "the read failed",
            ));
        }
        if let Ok(left) = self
            .faults
            .churn
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        {
            let entry = Entry::new(
                id.clone(),
                at(50_000 + i64::try_from(left).expect("fits")),
                Actor::new("churn").expect("valid actor"),
                EntryKind::LinkAdded(uri(&format!("urn:churn:{left}"))),
            )
            .expect("well formed");
            self.inner.append(&entry).await?;
        }
        Ok(())
    }
}

/// A digester that cannot hash one particular body, and hashes the rest.
struct PoisonedDigester {
    poison: Bytes,
}

impl Digester for PoisonedDigester {
    async fn digest(&self, bytes: Bytes) -> Result<DocumentId, DigestError> {
        if bytes == self.poison {
            Err(DigestError::new("the hash did not finish"))
        } else {
            BlockingDigester.digest(bytes).await
        }
    }
}

type TestLibrary = Library<TestLocation, SteppedClock, BlockingDigester>;

fn library_with(memory: &Arc<MemoryLocation>, faults: Faults, clock: SteppedClock) -> TestLibrary {
    Library::new(
        TestLocation {
            inner: Arc::clone(memory),
            faults,
            created: AtomicBool::new(false),
        },
        clock,
        BlockingDigester,
    )
}

/// A library over `memory` whose clock reads `start`, then 10 later each time.
fn library_at(memory: &Arc<MemoryLocation>, start: i64) -> TestLibrary {
    library_with(memory, Faults::default(), SteppedClock::new(start, 10))
}

fn memory() -> Arc<MemoryLocation> {
    Arc::new(MemoryLocation::new())
}

// ---- values ----

fn id_of(bytes: &[u8]) -> DocumentId {
    DocumentId::digest(bytes)
}

fn size_of(bytes: &[u8]) -> ByteSize {
    ByteSize::new(u64::try_from(bytes.len()).expect("fits"))
}

fn upload(bytes: &'static [u8]) -> Upload {
    Upload::new(id_of(bytes), size_of(bytes), Bytes::from_static(bytes))
}

fn actor() -> Actor {
    Actor::new("alice").expect("valid actor")
}

fn media_type() -> MediaType {
    MediaType::new("text/plain").expect("valid media type")
}

fn file_name() -> Option<FileName> {
    Some(FileName::new("a.txt").expect("valid file name"))
}

fn uri(text: &str) -> Uri {
    Uri::new(text).expect("valid uri")
}

fn reason() -> Reason {
    Reason::new("not needed").expect("valid reason")
}

fn at(ms: i64) -> Timestamp {
    Timestamp::from_unix_millis(ms)
}

async fn add(library: &TestLibrary, bytes: &'static [u8]) -> Result<Added, AddError> {
    library
        .add(
            upload(bytes),
            media_type(),
            file_name(),
            Origin::ByHand,
            actor(),
        )
        .await
}

async fn add_ok(library: &TestLibrary, bytes: &'static [u8]) -> Added {
    add(library, bytes).await.expect("added")
}

/// An `Added` entry written straight to the memory location, as a writer the
/// library knows nothing about would.
async fn append_added(memory: &MemoryLocation, id: &DocumentId, ms: i64, size: u64) {
    let entry = Entry::new(
        id.clone(),
        at(ms),
        Actor::new("other").expect("valid actor"),
        EntryKind::Added(Addition::new(ByteSize::new(size), media_type(), None)),
    )
    .expect("well formed");
    memory.append(&entry).await.expect("appended");
}

async fn append_removed(memory: &MemoryLocation, id: &DocumentId, ms: i64) {
    let entry = Entry::new(
        id.clone(),
        at(ms),
        Actor::new("other").expect("valid actor"),
        EntryKind::Removed(reason()),
    )
    .expect("well formed");
    memory.append(&entry).await.expect("appended");
}

async fn stored_bytes(memory: &MemoryLocation, id: &DocumentId) -> Option<Bytes> {
    memory
        .bytes(id)
        .await
        .expect("read")
        .map(|stored| stored.bytes().clone())
}

async fn entry_count(memory: &MemoryLocation, id: &DocumentId) -> usize {
    memory.entries(id).await.expect("read").len()
}

fn is_stored(record: &Record) -> bool {
    matches!(record.content(), Content::Stored(_))
}

fn is_removed(record: &Record) -> bool {
    matches!(record.content(), Content::Removed(_))
}

// ---- add ----

#[tokio::test]
async fn a_new_document_is_written_and_recorded() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let added = add_ok(&library, b"hello").await;
    assert_eq!(added.bytes(), BytesWrite::Written);
    assert_eq!(added.wrote(), Wrote::AdditionAndOrigin);
    let record = added.record();
    assert!(is_stored(record));
    assert_eq!(record.origins().len(), 1);
    assert_eq!(record.additions().len(), 1);
    assert_eq!(
        stored_bytes(&memory, &id_of(b"hello")).await,
        Some(Bytes::from_static(b"hello"))
    );
}

#[tokio::test]
async fn the_same_bytes_added_again_record_an_origin_and_nothing_else() {
    let memory = memory();
    add_ok(&library_at(&memory, 1000), b"hello").await;
    let again = add_ok(&library_at(&memory, 2000), b"hello").await;
    assert_eq!(again.bytes(), BytesWrite::AlreadyIntact);
    assert_eq!(again.wrote(), Wrote::OriginOnly);
    let record = again.record();
    assert_eq!(record.origins().len(), 2);
    assert_eq!(record.additions().len(), 1);
    match record.content() {
        Content::Stored(stored) => assert_eq!(stored.at(), &at(1000)),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn bytes_a_concurrent_add_wrote_first_are_already_intact() {
    let memory = memory();
    let faults = Faults {
        lose_the_race: true,
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(1000, 10));
    let added = add_ok(&library, b"hello").await;
    assert_eq!(added.bytes(), BytesWrite::AlreadyIntact);
    assert_eq!(added.wrote(), Wrote::AdditionAndOrigin);
    assert!(is_stored(added.record()));
}

#[tokio::test]
async fn a_claimed_id_or_size_that_differs_writes_nothing() {
    let memory = memory();
    let library = library_at(&memory, 1000);

    let wrong_id = Upload::new(
        id_of(b"something else"),
        size_of(b"hello"),
        Bytes::from_static(b"hello"),
    );
    let result = library
        .add(wrong_id, media_type(), None, Origin::ByHand, actor())
        .await;
    match result {
        Err(AddError::DigestMismatch { claimed, actual }) => {
            assert_eq!(claimed, id_of(b"something else"));
            assert_eq!(actual, id_of(b"hello"));
        }
        other => panic!("unexpected {other:?}"),
    }

    let wrong_size = Upload::new(
        id_of(b"hello"),
        ByteSize::new(99),
        Bytes::from_static(b"hello"),
    );
    let result = library
        .add(wrong_size, media_type(), None, Origin::ByHand, actor())
        .await;
    match result {
        Err(AddError::SizeMismatch { claimed, actual }) => {
            assert_eq!(claimed, ByteSize::new(99));
            assert_eq!(actual, 5);
        }
        other => panic!("unexpected {other:?}"),
    }

    assert!(memory.documents().await.expect("listed").is_empty());
}

#[tokio::test]
async fn an_origin_derived_from_the_document_itself_is_refused_and_writes_nothing() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let id = id_of(b"hello");
    let origin = Origin::Derived {
        from: id.clone(),
        tool: Tool::new("tool", "1").expect("valid tool"),
    };
    let result = library
        .add(upload(b"hello"), media_type(), None, origin, actor())
        .await;
    assert!(matches!(
        result,
        Err(AddError::Entry(EntryError::DerivedFromSelf))
    ));
    assert_eq!(stored_bytes(&memory, &id).await, None);
    assert_eq!(entry_count(&memory, &id).await, 0);
}

#[tokio::test]
async fn an_add_after_the_largest_time_is_refused_and_writes_nothing() {
    let memory = memory();
    let id = id_of(b"hello");
    append_added(&memory, &id, i64::MAX, 5).await;
    let library = library_at(&memory, 1000);
    match add(&library, b"hello").await {
        Err(AddError::Time(TimeError::Exhausted { last })) => assert_eq!(last, at(i64::MAX)),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(stored_bytes(&memory, &id).await, None);
    assert_eq!(entry_count(&memory, &id).await, 1);
}

#[tokio::test]
async fn corrupt_bytes_in_the_location_are_refused_and_left_as_they_are() {
    let memory = memory();
    let id = id_of(b"hello");
    memory
        .create_bytes(&id, Bytes::from_static(b"not hello"))
        .await
        .expect("created");
    let library = library_at(&memory, 1000);
    match add(&library, b"hello").await {
        Err(AddError::CorruptInLocation { id: found }) => assert_eq!(found, id),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        stored_bytes(&memory, &id).await,
        Some(Bytes::from_static(b"not hello"))
    );
    assert_eq!(entry_count(&memory, &id).await, 0);
}

#[tokio::test]
async fn a_read_back_that_differs_is_not_acknowledged_and_writes_no_entry() {
    let memory = memory();
    let faults = Faults {
        read_back_lie: Some(Bytes::from_static(b"another body")),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(1000, 10));
    match add(&library, b"hello").await {
        Err(AddError::ReadBackMismatch { id }) => assert_eq!(id, id_of(b"hello")),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(entry_count(&memory, &id_of(b"hello")).await, 0);
}

#[tokio::test]
async fn adding_after_a_removal_records_the_addition_again() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    let removed = library_at(&memory, 2000)
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    assert!(matches!(removed, Removed::Removed(_)));
    let again = add_ok(&library_at(&memory, 3000), b"hello").await;
    assert_eq!(again.bytes(), BytesWrite::Written);
    assert_eq!(again.wrote(), Wrote::AdditionAndOrigin);
    assert!(is_stored(again.record()));
}

#[tokio::test]
async fn a_document_whose_sizes_disagree_is_added_to_and_the_conflict_is_returned() {
    let memory = memory();
    let id = id_of(b"hello");
    append_added(&memory, &id, 1, 5).await;
    append_added(&memory, &id, 2, 9).await;
    let added = add_ok(&library_at(&memory, 1000), b"hello").await;
    assert_eq!(added.bytes(), BytesWrite::Written);
    assert!(
        added
            .record()
            .conflicts()
            .iter()
            .any(|conflict| matches!(conflict, Conflict::SizeDisagrees { .. }))
    );
}

#[tokio::test]
async fn a_document_with_an_unreadable_item_is_added_to_and_is_partial() {
    let memory = memory();
    let faults = Faults {
        extra_items: vec![Decoded::Unreadable(Unreadable::new(
            b"junk".to_vec(),
            UnreadableWhy::Undecodable,
        ))],
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(1000, 10));
    let added = add_ok(&library, b"hello").await;
    assert!(is_stored(added.record()));
    assert_eq!(added.record().completeness(), Completeness::Partial);
}

// ---- time ----

#[tokio::test]
async fn a_clock_that_goes_back_still_puts_a_later_entry_after_an_earlier_one() {
    let memory = memory();
    // Reads 1000, 900, 800: every reading is before the one entry already read.
    let library = library_with(&memory, Faults::default(), SteppedClock::new(1000, -100));
    let id = id_of(b"hello");
    add_ok(&library, b"hello").await;
    let linked = library
        .link(&id, uri("urn:x"), actor())
        .await
        .expect("linked");
    assert_eq!(linked.links(), [uri("urn:x")]);
    let unlinked = library
        .unlink(&id, uri("urn:x"), actor())
        .await
        .expect("unlinked");
    assert!(unlinked.links().is_empty());
}

// ---- get ----

#[tokio::test]
async fn get_returns_the_bytes_of_a_stored_document() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    add_ok(&library, b"hello").await;
    let fetched = library.get(&id_of(b"hello")).await.expect("answered");
    // The answer carries the add the record states, so that the media type of the
    // bytes is known without reading the record again.
    let record = library.record(&id_of(b"hello")).await.expect("read");
    let Content::Stored(stated) = record.content() else {
        panic!("the record says stored");
    };
    let Fetched::Bytes { bytes, added } = fetched else {
        panic!("bytes");
    };
    assert_eq!(bytes, Bytes::from_static(b"hello"));
    assert_eq!(&added, stated);
}

#[tokio::test]
async fn get_says_not_stored_for_an_unknown_and_for_a_removed_document() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    assert_eq!(
        library.get(&id_of(b"hello")).await.expect("answered"),
        Fetched::NotStored(Content::Absent)
    );
    add_ok(&library, b"hello").await;
    library
        .remove(&id_of(b"hello"), reason(), actor())
        .await
        .expect("removed");
    assert!(matches!(
        library.get(&id_of(b"hello")).await.expect("answered"),
        Fetched::NotStored(Content::Removed(_))
    ));
}

#[tokio::test]
async fn get_says_missing_when_the_record_says_stored_and_the_bytes_are_gone() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let id = id_of(b"hello");
    add_ok(&library, b"hello").await;
    memory.delete_bytes(&id).await.expect("deleted");
    assert!(matches!(
        library.get(&id).await.expect("answered"),
        Fetched::Missing(_)
    ));
}

#[tokio::test]
async fn get_does_not_hand_out_corrupt_bytes() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let id = id_of(b"hello");
    add_ok(&library, b"hello").await;
    memory.delete_bytes(&id).await.expect("deleted");
    memory
        .create_bytes(&id, Bytes::from_static(b"not hello"))
        .await
        .expect("created");
    assert!(matches!(
        library.get(&id).await.expect("answered"),
        Fetched::Corrupt(_)
    ));
}

// ---- link and unlink ----

#[tokio::test]
async fn link_and_unlink_write_on_a_stored_document() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let id = id_of(b"hello");
    add_ok(&library, b"hello").await;
    let linked = library
        .link(&id, uri("urn:x"), actor())
        .await
        .expect("linked");
    assert_eq!(linked.links(), [uri("urn:x")]);
    let unlinked = library
        .unlink(&id, uri("urn:x"), actor())
        .await
        .expect("unlinked");
    assert!(unlinked.links().is_empty());
}

#[tokio::test]
async fn link_and_unlink_refuse_a_document_that_is_not_stored() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let id = id_of(b"hello");

    match library.link(&id, uri("urn:x"), actor()).await {
        Err(LinkError::NotStored { content }) => assert_eq!(content, Content::Absent),
        other => panic!("unexpected {other:?}"),
    }

    add_ok(&library, b"hello").await;
    library
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    match library.unlink(&id, uri("urn:x"), actor()).await {
        Err(LinkError::NotStored { content }) => assert!(matches!(content, Content::Removed(_))),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(entry_count(&memory, &id).await, 3);
}

// ---- remove ----

#[tokio::test]
async fn remove_of_intact_bytes_of_a_stored_document_records_and_deletes() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    let removed = library_at(&memory, 2000)
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    match removed {
        Removed::Removed(record) => {
            assert!(is_removed(&record));
            assert_eq!(record.removals().len(), 1);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(stored_bytes(&memory, &id).await, None);
}

#[tokio::test]
async fn remove_of_intact_bytes_after_a_recorded_removal_only_deletes() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    append_removed(&memory, &id, 1500).await;
    let before = entry_count(&memory, &id).await;
    let removed = library_at(&memory, 2000)
        .remove(&id, reason(), actor())
        .await
        .expect("completed");
    match removed {
        Removed::Completed(record) => assert_eq!(record.removals().len(), 1),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(stored_bytes(&memory, &id).await, None);
    assert_eq!(entry_count(&memory, &id).await, before);
}

#[tokio::test]
async fn remove_of_intact_bytes_nothing_recorded_writes_a_removal_with_no_previous_content() {
    let memory = memory();
    let id = id_of(b"hello");
    memory
        .create_bytes(&id, Bytes::from_static(b"hello"))
        .await
        .expect("created");
    let removed = library_at(&memory, 1000)
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    match removed {
        Removed::Removed(record) => match record.content() {
            Content::Removed(removal) => assert!(removal.was().is_none()),
            other => panic!("unexpected {other:?}"),
        },
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(stored_bytes(&memory, &id).await, None);
}

#[tokio::test]
async fn remove_of_a_stored_document_whose_bytes_are_gone_records_the_removal() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    memory.delete_bytes(&id).await.expect("deleted");
    let removed = library_at(&memory, 2000)
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    match removed {
        Removed::Removed(record) => assert!(is_removed(&record)),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn remove_of_a_removed_document_with_no_bytes_does_nothing() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    library_at(&memory, 2000)
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    let before = entry_count(&memory, &id).await;
    let again = library_at(&memory, 3000)
        .remove(&id, reason(), actor())
        .await
        .expect("answered");
    match again {
        Removed::NothingToRemove(record) => assert_eq!(record.removals().len(), 1),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(entry_count(&memory, &id).await, before);
}

#[tokio::test]
async fn remove_of_a_document_nothing_is_known_about_does_nothing() {
    let memory = memory();
    let id = id_of(b"hello");
    let removed = library_at(&memory, 1000)
        .remove(&id, reason(), actor())
        .await
        .expect("answered");
    assert!(matches!(removed, Removed::NothingToRemove(_)));
    assert_eq!(entry_count(&memory, &id).await, 0);
}

#[tokio::test]
async fn remove_refuses_corrupt_bytes_whatever_the_record_says() {
    let corrupt = Bytes::from_static(b"not hello");
    let id = id_of(b"hello");

    // The record says stored.
    let memory_stored = memory();
    add_ok(&library_at(&memory_stored, 1000), b"hello").await;
    memory_stored.delete_bytes(&id).await.expect("deleted");
    memory_stored
        .create_bytes(&id, corrupt.clone())
        .await
        .expect("created");

    // The record says removed.
    let memory_removed = memory();
    add_ok(&library_at(&memory_removed, 1000), b"hello").await;
    library_at(&memory_removed, 2000)
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    memory_removed
        .create_bytes(&id, corrupt.clone())
        .await
        .expect("created");

    // The record says nothing.
    let memory_absent = memory();
    memory_absent
        .create_bytes(&id, corrupt.clone())
        .await
        .expect("created");

    for memory in [memory_stored, memory_removed, memory_absent] {
        let before = entry_count(&memory, &id).await;
        let result = library_at(&memory, 5000)
            .remove(&id, reason(), actor())
            .await;
        match result {
            Err(RemoveError::Corrupt { id: found }) => assert_eq!(found, id),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(stored_bytes(&memory, &id).await, Some(corrupt.clone()));
        assert_eq!(entry_count(&memory, &id).await, before);
    }
}

#[tokio::test]
async fn a_failed_delete_leaves_a_removed_record_and_a_second_remove_completes_it() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;

    let fail_delete = Arc::new(AtomicBool::new(true));
    let faults = Faults {
        fail_delete: Arc::clone(&fail_delete),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    match library.remove(&id, reason(), actor()).await {
        Err(RemoveError::Location(error)) => {
            assert_eq!(error.kind(), LocationErrorKind::Unavailable);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(is_removed(&library.record(&id).await.expect("read")));
    assert!(stored_bytes(&memory, &id).await.is_some());

    fail_delete.store(false, Ordering::SeqCst);
    let completed = library.remove(&id, reason(), actor()).await.expect("done");
    assert!(matches!(completed, Removed::Completed(_)));
    assert_eq!(stored_bytes(&memory, &id).await, None);
}

// ---- list ----

#[tokio::test]
async fn list_has_documents_with_only_bytes_or_only_entries_once_each() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let both = id_of(b"both");
    let only_bytes = id_of(b"only bytes");
    let only_entries = id_of(b"only entries");
    add_ok(&library, b"both").await;
    memory
        .create_bytes(&only_bytes, Bytes::from_static(b"only bytes"))
        .await
        .expect("created");
    append_added(&memory, &only_entries, 1, 12).await;

    let mut expected = vec![both, only_bytes, only_entries];
    expected.sort();
    assert_eq!(library.list().await.expect("listed"), expected);
}

// ---- summaries ----

const FIVE: [&[u8]; 5] = [b"one", b"two", b"three", b"four", b"five"];

fn size_of_page(count: u32) -> PageSize {
    PageSize::new(count).expect("in range")
}

/// A library with the five documents of `FIVE` added; the ids in order.
async fn five_documents(faults: Faults) -> (TestLibrary, Vec<DocumentId>) {
    let memory = memory();
    let library = library_with(&memory, faults, SteppedClock::new(1000, 10));
    for bytes in FIVE {
        add_ok(&library, bytes).await;
    }
    let mut ids: Vec<DocumentId> = FIVE.iter().map(|bytes| id_of(bytes)).collect();
    ids.sort();
    (library, ids)
}

fn documents_of(page: &Page) -> Vec<DocumentId> {
    page.records()
        .iter()
        .map(|record| record.document().clone())
        .collect()
}

#[tokio::test]
async fn pages_cut_the_listing_in_the_order_of_the_ids() {
    let (library, ids) = five_documents(Faults::default()).await;

    let first = library
        .summaries(&Start::First, size_of_page(2))
        .await
        .expect("page");
    assert_eq!(documents_of(&first), ids[0..2]);
    assert_eq!(first.next(), &Next::After(ids[1].clone()));

    let second = library
        .summaries(&Start::After(ids[1].clone()), size_of_page(2))
        .await
        .expect("page");
    assert_eq!(documents_of(&second), ids[2..4]);
    assert_eq!(second.next(), &Next::After(ids[3].clone()));

    let last = library
        .summaries(&Start::After(ids[3].clone()), size_of_page(2))
        .await
        .expect("page");
    assert_eq!(documents_of(&last), ids[4..5]);
    assert_eq!(last.next(), &Next::End);
}

#[tokio::test]
async fn a_page_that_ends_exactly_at_the_last_document_says_end() {
    let (library, ids) = five_documents(Faults::default()).await;

    let page = library
        .summaries(&Start::First, size_of_page(5))
        .await
        .expect("page");
    assert_eq!(documents_of(&page), ids);
    assert_eq!(page.next(), &Next::End);

    let bigger = library
        .summaries(&Start::First, PageSize::MAX)
        .await
        .expect("page");
    assert_eq!(documents_of(&bigger), ids);
    assert_eq!(bigger.next(), &Next::End);
}

#[tokio::test]
async fn a_start_after_the_last_id_is_an_empty_page_that_ends() {
    let (library, ids) = five_documents(Faults::default()).await;
    let page = library
        .summaries(&Start::After(ids[4].clone()), size_of_page(2))
        .await
        .expect("page");
    assert!(page.records().is_empty());
    assert_eq!(page.next(), &Next::End);
}

#[tokio::test]
async fn a_start_that_is_not_listed_begins_at_the_next_id_and_an_id_is_never_repeated() {
    let (library, ids) = five_documents(Faults::default()).await;
    // Greater than the third id and smaller than the fourth, and not a document.
    let mut between = ids[2].to_string().into_bytes();
    let last = between.len() - 1;
    between[last] = if between[last] == b'f' {
        b'e'
    } else {
        between[last] + 1
    };
    let between: DocumentId = String::from_utf8(between)
        .expect("text")
        .parse()
        .expect("an id");
    assert!(ids[2] < between);
    let page = library
        .summaries(&Start::After(between.clone()), size_of_page(2))
        .await
        .expect("page");
    assert!(
        page.records()
            .iter()
            .all(|record| *record.document() > between)
    );
    assert!(!documents_of(&page).contains(&ids[2]));

    // After an id that is listed, that id is not in the page.
    let after = library
        .summaries(&Start::After(ids[0].clone()), PageSize::MAX)
        .await
        .expect("page");
    assert_eq!(documents_of(&after), ids[1..]);
}

#[tokio::test]
async fn an_empty_space_is_an_empty_page_that_ends() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let page = library
        .summaries(&Start::First, PageSize::DEFAULT)
        .await
        .expect("page");
    assert!(page.records().is_empty());
    assert_eq!(page.next(), &Next::End);
}

#[tokio::test]
async fn a_record_that_cannot_be_read_fails_the_page() {
    let mut ids: Vec<DocumentId> = FIVE.iter().map(|bytes| id_of(bytes)).collect();
    ids.sort();
    let memory = memory();
    let faults = Faults {
        fail_entries: Some(ids[1].clone()),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(1000, 10));
    // Written through a library that does not fail, then read through this one.
    let writer = library_at(&memory, 1000);
    for bytes in FIVE {
        add_ok(&writer, bytes).await;
    }
    let failed = library.summaries(&Start::First, size_of_page(3)).await;
    assert!(failed.is_err());
    // A page that does not reach the document is read.
    let after = library
        .summaries(&Start::After(ids[1].clone()), size_of_page(3))
        .await;
    assert_eq!(documents_of(&after.expect("page")), ids[2..5]);
}

#[tokio::test]
async fn a_failed_listing_fails_the_page() {
    let fail = Arc::new(AtomicBool::new(true));
    let memory = memory();
    let library = library_with(
        &memory,
        Faults {
            fail_documents: Arc::clone(&fail),
            ..Faults::default()
        },
        SteppedClock::new(1000, 10),
    );
    assert!(
        library
            .summaries(&Start::First, PageSize::DEFAULT)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_page_lists_once_and_reads_at_most_its_size_of_records() {
    let documents_calls = Arc::new(AtomicUsize::new(0));
    let entries_calls = Arc::new(AtomicUsize::new(0));
    let (library, ids) = five_documents(Faults {
        documents_calls: Arc::clone(&documents_calls),
        entries_calls: Arc::clone(&entries_calls),
        ..Faults::default()
    })
    .await;

    for (start, size, shown) in [
        (Start::First, 2_u32, 2_usize),
        (Start::After(ids[1].clone()), 2, 2),
        (Start::After(ids[3].clone()), 2, 1),
        (Start::First, 200, 5),
        (Start::After(ids[4].clone()), 3, 0),
    ] {
        documents_calls.store(0, Ordering::SeqCst);
        entries_calls.store(0, Ordering::SeqCst);
        let page = library
            .summaries(&start, size_of_page(size))
            .await
            .expect("page");
        assert_eq!(page.records().len(), shown);
        assert_eq!(documents_calls.load(Ordering::SeqCst), 1, "{start:?}");
        assert_eq!(entries_calls.load(Ordering::SeqCst), shown, "{start:?}");
        assert!(
            entries_calls.load(Ordering::SeqCst) <= usize::try_from(size).expect("fits"),
            "{start:?}"
        );
    }
}

#[tokio::test]
async fn a_partial_record_is_in_the_page_as_partial_with_what_it_could_not_read() {
    let junk = Unreadable::new(b"junk".to_vec(), UnreadableWhy::Undecodable);
    let (library, ids) = five_documents(Faults {
        extra_items: vec![Decoded::Unreadable(junk)],
        ..Faults::default()
    })
    .await;
    let page = library
        .summaries(&Start::First, size_of_page(2))
        .await
        .expect("page");
    assert_eq!(documents_of(&page), ids[0..2]);
    for record in page.records() {
        assert_eq!(record.completeness(), Completeness::Partial);
        assert_eq!(record.unreadable().len(), 1);
    }
}

#[tokio::test]
async fn removed_documents_and_documents_with_only_entries_are_in_the_pages() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    add_ok(&library, b"kept").await;
    add_ok(&library, b"gone").await;
    library
        .remove(&id_of(b"gone"), reason(), actor())
        .await
        .expect("removed");
    let only_entries = id_of(b"only entries");
    append_added(&memory, &only_entries, 1, 12).await;

    let page = library
        .summaries(&Start::First, PageSize::DEFAULT)
        .await
        .expect("page");
    let mut expected = vec![id_of(b"kept"), id_of(b"gone"), only_entries];
    expected.sort();
    assert_eq!(documents_of(&page), expected);
    assert_eq!(page.next(), &Next::End);
}

// ---- verify ----

/// The same length as `hello`, and not `hello`.
const SAME_LENGTH: &[u8] = b"jello";
/// Not as long as `hello`.
const OTHER_LENGTH: &[u8] = b"not hello";

/// Puts `bytes` under `id`, whatever was there: a place that holds what it
/// should not.
async fn put_bytes(memory: &MemoryLocation, id: &DocumentId, bytes: &'static [u8]) {
    memory.delete_bytes(id).await.expect("deleted");
    memory
        .create_bytes(id, Bytes::from_static(bytes))
        .await
        .expect("created");
}

/// An entry that is not an add, written straight to the memory location: a
/// document the record knows something about but not that it is stored.
async fn append_link(memory: &MemoryLocation, id: &DocumentId, ms: i64) {
    let entry = Entry::new(
        id.clone(),
        at(ms),
        Actor::new("other").expect("valid actor"),
        EntryKind::LinkAdded(uri("urn:x")),
    )
    .expect("well formed");
    memory.append(&entry).await.expect("appended");
}

fn yes() -> SetAside {
    SetAside::Yes(Actor::new("verifier").expect("valid actor"))
}

async fn run(library: &TestLibrary, level: Level, set_aside: SetAside) -> Report {
    library.verify(level, set_aside).await.expect("verified")
}

fn line<'a>(report: &'a Report, id: &DocumentId) -> &'a Line {
    report
        .lines()
        .iter()
        .find(|line| line.id() == id)
        .expect("a line for the document")
}

fn read_finding<'a>(report: &'a Report, id: &DocumentId) -> &'a ReadFinding<(), ()> {
    match line(report, id) {
        Line::Found {
            finding: Finding::Read(finding),
            ..
        } => finding,
        other => panic!("unexpected {other:?}"),
    }
}

fn size_finding<'a>(report: &'a Report, id: &DocumentId) -> &'a SizeFinding {
    match line(report, id) {
        Line::Found {
            finding: Finding::Size(finding),
            ..
        } => finding,
        other => panic!("unexpected {other:?}"),
    }
}

fn set_aside_line<'a>(report: &'a Report, id: &DocumentId) -> (&'a Corruption<()>, &'a Attempt) {
    match line(report, id) {
        Line::SetAsideTried {
            corruption,
            attempt,
            ..
        } => (corruption, attempt),
        other => panic!("unexpected {other:?}"),
    }
}

fn set_aside_note(record: &Record) -> &SetAsideNote {
    match record.content() {
        Content::SetAside(note) => note,
        other => panic!("unexpected {other:?}"),
    }
}

fn kind_of(error: &LocationError) -> LocationErrorKind {
    error.kind()
}

// -- Content: every row of the table for a read --

#[tokio::test]
async fn verify_finds_intact_bytes_of_a_stored_document_healthy() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    let report = run(&library_at(&memory, 2000), Level::Content, SetAside::No).await;
    assert_eq!(report.level(), &Level::Content);
    assert_eq!(report.lines().len(), 1);
    assert_eq!(read_finding(&report, &id), &ReadFinding::Healthy(()));
    match line(&report, &id) {
        Line::Found { completeness, .. } => assert_eq!(completeness, &Completeness::Complete),
        other => panic!("unexpected {other:?}"),
    }
    let counts = report.counts();
    assert_eq!(counts.healthy, 1);
    assert_eq!(counts.total(), 1);
}

#[tokio::test]
async fn verify_finds_missing_bytes_of_a_stored_document_and_add_restores_them() {
    let memory = memory();
    let id = id_of(b"hello");
    let library = library_at(&memory, 1000);
    add_ok(&library, b"hello").await;
    memory.delete_bytes(&id).await.expect("deleted");

    let report = run(&library, Level::Content, SetAside::No).await;
    match read_finding(&report, &id) {
        ReadFinding::Absent(Absence::Missing(addition)) => {
            assert_eq!(addition.value().size().get(), 5);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.counts().missing, 1);

    // The record says stored, so adding the same bytes writes them again.
    let again = add_ok(&library, b"hello").await;
    assert_eq!(again.bytes(), BytesWrite::Written);
    assert_eq!(again.wrote(), Wrote::OriginOnly);
    assert_eq!(
        bytes_of(library.get(&id).await.expect("answered")),
        Bytes::from_static(b"hello")
    );
    let report = run(&library, Level::Content, SetAside::No).await;
    assert_eq!(read_finding(&report, &id), &ReadFinding::Healthy(()));
}

#[tokio::test]
async fn verify_finds_no_bytes_of_a_document_that_is_not_stored_as_not_stored() {
    let memory = memory();
    let removed_id = id_of(b"removed");
    let library = library_at(&memory, 1000);
    add_ok(&library, b"removed").await;
    library
        .remove(&removed_id, reason(), actor())
        .await
        .expect("removed");
    let linked_id = id_of(b"only a link");
    append_link(&memory, &linked_id, 1).await;

    let report = run(&library, Level::Content, SetAside::No).await;
    match read_finding(&report, &removed_id) {
        ReadFinding::Absent(Absence::NotStored(Content::Removed(_))) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        read_finding(&report, &linked_id),
        &ReadFinding::Absent(Absence::NotStored(Content::Absent))
    );
    assert_eq!(report.counts().not_stored, 2);
}

#[tokio::test]
async fn verify_finds_intact_bytes_after_a_recorded_removal_as_an_unfinished_removal() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    append_removed(&memory, &id, 1500).await;
    let report = run(&library_at(&memory, 2000), Level::Content, SetAside::No).await;
    match read_finding(&report, &id) {
        ReadFinding::Unexpected(Unexpected::UnfinishedRemoval(removal), ()) => {
            assert_eq!(removal.removal().at(), &at(1500));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.counts().unexpected, 1);
}

#[tokio::test]
async fn verify_finds_intact_bytes_nothing_records_as_unrecorded() {
    let memory = memory();
    let id = id_of(b"hello");
    memory
        .create_bytes(&id, Bytes::from_static(b"hello"))
        .await
        .expect("created");
    let report = run(&library_at(&memory, 1000), Level::Content, SetAside::No).await;
    assert_eq!(
        read_finding(&report, &id),
        &ReadFinding::Unexpected(Unexpected::Unrecorded, ())
    );
}

#[tokio::test]
async fn verify_finds_corrupt_bytes_whatever_the_record_says_and_moves_nothing_without_set_aside() {
    let memory = memory();
    // The record says stored.
    let stored_id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &stored_id, OTHER_LENGTH).await;
    // The record says nothing.
    let bare_id = id_of(b"bare");
    put_bytes(&memory, &bare_id, b"not bare").await;
    let before = (
        entry_count(&memory, &stored_id).await,
        entry_count(&memory, &bare_id).await,
    );

    let report = run(&library_at(&memory, 2000), Level::Content, SetAside::No).await;
    match read_finding(&report, &stored_id) {
        ReadFinding::Corrupt(corruption) => {
            assert_eq!(corruption.actual(), &id_of(OTHER_LENGTH));
            assert!(matches!(corruption.was(), Content::Stored(_)));
        }
        other => panic!("unexpected {other:?}"),
    }
    match read_finding(&report, &bare_id) {
        ReadFinding::Corrupt(corruption) => assert_eq!(corruption.was(), &Content::Absent),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(report.counts().corrupt, 2);
    assert_eq!(
        stored_bytes(&memory, &stored_id).await,
        Some(Bytes::from_static(OTHER_LENGTH))
    );
    assert_eq!(
        stored_bytes(&memory, &bare_id).await,
        Some(Bytes::from_static(b"not bare"))
    );
    assert_eq!(
        (
            entry_count(&memory, &stored_id).await,
            entry_count(&memory, &bare_id).await
        ),
        before
    );
    assert!(
        memory
            .set_aside_copies(&stored_id)
            .expect("listed")
            .is_empty()
    );
}

#[tokio::test]
async fn verify_has_one_line_for_each_document_in_the_order_of_their_ids() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    for bytes in [&b"one"[..], b"two", b"three", b"four"] {
        let body = Bytes::copy_from_slice(bytes);
        library
            .add(
                Upload::new(id_of(bytes), size_of(bytes), body),
                media_type(),
                None,
                Origin::ByHand,
                actor(),
            )
            .await
            .expect("added");
    }
    // Only bytes, and only entries: still one line each, none twice.
    memory
        .create_bytes(&id_of(b"five"), Bytes::from_static(b"five"))
        .await
        .expect("created");
    append_link(&memory, &id_of(b"six"), 1).await;

    for level in [Level::Exists, Level::Content] {
        let report = run(&library, level, SetAside::No).await;
        let ids: Vec<DocumentId> = report.lines().iter().map(|l| l.id().clone()).collect();
        assert_eq!(ids, library.list().await.expect("listed"));
        assert_eq!(ids.len(), 6);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(report.counts().total(), 6);
    }
}

#[tokio::test]
async fn a_line_says_when_the_record_it_was_judged_against_is_partial() {
    let memory = memory();
    add_ok(&library_at(&memory, 1000), b"hello").await;
    let faults = Faults {
        extra_items: vec![Decoded::Unreadable(Unreadable::new(
            b"junk".to_vec(),
            UnreadableWhy::Undecodable,
        ))],
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    for level in [Level::Exists, Level::Content] {
        let report = run(&library, level, SetAside::No).await;
        match line(&report, &id_of(b"hello")) {
            Line::Found { completeness, .. } => assert_eq!(completeness, &Completeness::Partial),
            other => panic!("unexpected {other:?}"),
        }
    }
}

// -- Exists: every row of the table for a size --

#[tokio::test]
async fn verify_at_exists_sizes_every_document_and_reads_none() {
    let memory = memory();
    let library = library_at(&memory, 1000);

    let healthy = id_of(b"hello");
    add_ok(&library, b"hello").await;

    // The same length, so a size cannot tell it from the right bytes.
    let same_length = id_of(b"world");
    add_ok(&library, b"world").await;
    put_bytes(&memory, &same_length, b"words").await;

    let mismatch = id_of(b"mismatch");
    add_ok(&library, b"mismatch").await;
    put_bytes(&memory, &mismatch, b"short").await;

    let missing = id_of(b"missing");
    add_ok(&library, b"missing").await;
    memory.delete_bytes(&missing).await.expect("deleted");

    let removed = id_of(b"removed");
    add_ok(&library, b"removed").await;
    library
        .remove(&removed, reason(), actor())
        .await
        .expect("removed");

    let unfinished = id_of(b"unfinished");
    add_ok(&library, b"unfinished").await;
    append_removed(&memory, &unfinished, 1500).await;

    let unrecorded = id_of(b"unrecorded");
    memory
        .create_bytes(&unrecorded, Bytes::from_static(b"unrecorded"))
        .await
        .expect("created");

    let report = run(&library, Level::Exists, SetAside::No).await;
    assert_eq!(report.level(), &Level::Exists);
    assert_eq!(size_finding(&report, &healthy), &SizeFinding::Healthy);
    assert_eq!(size_finding(&report, &same_length), &SizeFinding::Healthy);
    match size_finding(&report, &mismatch) {
        SizeFinding::SizeMismatch { stored, recorded } => {
            assert_eq!(stored.get(), 5);
            assert_eq!(recorded.value().size().get(), 8);
        }
        other => panic!("unexpected {other:?}"),
    }
    match size_finding(&report, &missing) {
        SizeFinding::Absent(Absence::Missing(_)) => {}
        other => panic!("unexpected {other:?}"),
    }
    match size_finding(&report, &removed) {
        SizeFinding::Absent(Absence::NotStored(Content::Removed(_))) => {}
        other => panic!("unexpected {other:?}"),
    }
    match size_finding(&report, &unfinished) {
        SizeFinding::Unexpected(Unexpected::UnfinishedRemoval(_)) => {}
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        size_finding(&report, &unrecorded),
        &SizeFinding::Unexpected(Unexpected::Unrecorded)
    );

    let counts = report.counts();
    assert_eq!(counts.healthy, 2);
    assert_eq!(counts.size_mismatch, 1);
    assert_eq!(counts.missing, 1);
    assert_eq!(counts.not_stored, 1);
    assert_eq!(counts.unexpected, 2);
    assert_eq!(counts.total(), report.lines().len());

    // Reading finds what a size cannot.
    let report = run(&library, Level::Content, SetAside::No).await;
    assert!(matches!(
        read_finding(&report, &same_length),
        ReadFinding::Corrupt(_)
    ));
}

#[tokio::test]
async fn verify_does_not_set_aside_at_exists_even_when_asked() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let same_length = id_of(b"hello");
    add_ok(&library, b"hello").await;
    put_bytes(&memory, &same_length, SAME_LENGTH).await;
    let mismatch = id_of(b"mismatch");
    add_ok(&library, b"mismatch").await;
    put_bytes(&memory, &mismatch, b"short").await;
    let before = (
        entry_count(&memory, &same_length).await,
        entry_count(&memory, &mismatch).await,
    );

    let report = run(&library, Level::Exists, yes()).await;
    assert!(
        report
            .lines()
            .iter()
            .all(|line| matches!(line, Line::Found { .. }))
    );
    assert_eq!(
        stored_bytes(&memory, &same_length).await,
        Some(Bytes::from_static(SAME_LENGTH))
    );
    assert_eq!(
        stored_bytes(&memory, &mismatch).await,
        Some(Bytes::from_static(b"short"))
    );
    assert_eq!(
        (
            entry_count(&memory, &same_length).await,
            entry_count(&memory, &mismatch).await
        ),
        before
    );
}

// -- Sample --

fn in_part(id: &DocumentId, part: u64, of: u64) -> bool {
    let first = <[u8; 8]>::try_from(&id.as_bytes()[..8]).expect("eight bytes");
    u64::from_be_bytes(first) % of == part
}

#[tokio::test]
async fn a_sample_reads_the_documents_of_its_part_and_only_sizes_the_rest() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let mut ids = Vec::new();
    for n in 0..12 {
        let body = format!("document number {n}").into_bytes();
        let id = DocumentId::digest(&body);
        let size = ByteSize::new(u64::try_from(body.len()).expect("fits"));
        library
            .add(
                Upload::new(id.clone(), size, Bytes::from(body.clone())),
                media_type(),
                None,
                Origin::ByHand,
                actor(),
            )
            .await
            .expect("added");
        // The same length and not the same bytes: only a read can tell.
        memory.delete_bytes(&id).await.expect("deleted");
        memory
            .create_bytes(&id, Bytes::from(vec![b'X'; body.len()]))
            .await
            .expect("created");
        ids.push(id);
    }

    let of = 3;
    let mut found = Vec::new();
    for part in 0..of {
        let level = Level::Sample(Sample::new(part, of).expect("a part"));
        let report = run(&library, level.clone(), SetAside::No).await;
        assert_eq!(report.level(), &level);
        assert_eq!(report.lines().len(), ids.len());
        for id in &ids {
            if in_part(id, part, of) {
                assert!(matches!(read_finding(&report, id), ReadFinding::Corrupt(_)));
                found.push(id.clone());
            } else {
                assert_eq!(size_finding(&report, id), &SizeFinding::Healthy);
            }
        }
    }
    // Every part from zero to one less than how many there are, together, read
    // every document once.
    found.sort();
    let mut expected = ids.clone();
    expected.sort();
    assert_eq!(found, expected);
}

#[tokio::test]
async fn a_sample_takes_what_level_check_says() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    for n in 0..8 {
        let body = format!("document number {n}").into_bytes();
        let id = DocumentId::digest(&body);
        let size = ByteSize::new(u64::try_from(body.len()).expect("fits"));
        library
            .add(
                Upload::new(id, size, Bytes::from(body)),
                media_type(),
                None,
                Origin::ByHand,
                actor(),
            )
            .await
            .expect("added");
    }
    let level = Level::Sample(Sample::new(1, 2).expect("a part"));
    let report = run(&library, level.clone(), SetAside::No).await;
    for line in report.lines() {
        let expected = level.check(line.id());
        match (expected, line) {
            (
                Check::Read,
                Line::Found {
                    finding: Finding::Read(_),
                    ..
                },
            )
            | (
                Check::Size,
                Line::Found {
                    finding: Finding::Size(_),
                    ..
                },
            ) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
}

// -- set aside --

#[tokio::test]
async fn set_aside_moves_corrupt_bytes_and_records_it() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;

    let library = library_at(&memory, 2000);
    let report = run(&library, Level::Content, yes()).await;
    let (corruption, attempt) = set_aside_line(&report, &id);
    assert!(matches!(attempt, Attempt::Moved), "{attempt:?}");
    assert_eq!(corruption.actual(), &id_of(SAME_LENGTH));
    assert!(matches!(corruption.was(), Content::Stored(_)));
    assert_eq!(report.counts().set_aside_tried, 1);
    assert_eq!(report.counts().corrupt, 0);

    // The bytes are not under the name any more and were not deleted.
    assert_eq!(stored_bytes(&memory, &id).await, None);
    let copies = memory.set_aside_copies(&id).expect("listed");
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].1, Bytes::from_static(SAME_LENGTH));

    // The record says what happened, by whom and when, and what was stored.
    let record = library.record(&id).await.expect("read");
    let note = set_aside_note(&record);
    assert_eq!(note.set_aside().value(), &id_of(SAME_LENGTH));
    assert_eq!(note.set_aside().actor().as_str(), "verifier");
    assert_eq!(note.set_aside().at(), &at(2000));
    assert_eq!(note.was().expect("stored before").value().size().get(), 5);
    assert_eq!(record.set_asides().len(), 1);

    // What a next verify says: nothing is stored under the name, and the
    // record does not say it is.
    let again = run(&library, Level::Content, SetAside::No).await;
    assert_eq!(
        read_finding(&again, &id),
        &ReadFinding::Absent(Absence::NotStored(record.content().clone()))
    );
}

#[tokio::test]
async fn a_corrupt_document_is_refused_until_it_is_set_aside_and_then_add_and_remove_succeed() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let library = library_at(&memory, 2000);

    // Before: neither add nor remove goes past corrupt bytes.
    assert!(matches!(
        add(&library, b"hello").await,
        Err(AddError::CorruptInLocation { .. })
    ));
    assert!(matches!(
        library.remove(&id, reason(), actor()).await,
        Err(RemoveError::Corrupt { .. })
    ));

    let report = run(&library, Level::Content, yes()).await;
    assert!(matches!(set_aside_line(&report, &id).1, Attempt::Moved));

    // After: get says it is not stored, and remove has nothing to remove.
    assert!(matches!(
        library.get(&id).await.expect("answered"),
        Fetched::NotStored(Content::SetAside(_))
    ));
    let before = entry_count(&memory, &id).await;
    match library
        .remove(&id, reason(), actor())
        .await
        .expect("answered")
    {
        Removed::NothingToRemove(record) => {
            assert!(matches!(record.content(), Content::SetAside(_)))
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(entry_count(&memory, &id).await, before);

    // Add stores the right bytes again and records the addition.
    let added = add_ok(&library, b"hello").await;
    assert_eq!(added.bytes(), BytesWrite::Written);
    assert_eq!(added.wrote(), Wrote::AdditionAndOrigin);
    assert!(is_stored(added.record()));
    assert_eq!(added.record().additions().len(), 2);
    assert_eq!(
        bytes_of(library.get(&id).await.expect("answered")),
        Bytes::from_static(b"hello")
    );
    // The set-aside copy is still there.
    assert_eq!(memory.set_aside_copies(&id).expect("listed").len(), 1);

    // And so does remove.
    let removed = library
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    assert!(matches!(removed, Removed::Removed(_)));
    assert_eq!(stored_bytes(&memory, &id).await, None);
}

#[tokio::test]
async fn corrupt_bytes_nothing_records_are_set_aside_with_nothing_before_them() {
    let memory = memory();
    let id = id_of(b"hello");
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let library = library_at(&memory, 1000);
    let report = run(&library, Level::Content, yes()).await;
    let (corruption, attempt) = set_aside_line(&report, &id);
    assert!(matches!(attempt, Attempt::Moved));
    assert_eq!(corruption.was(), &Content::Absent);

    let record = library.record(&id).await.expect("read");
    assert_eq!(set_aside_note(&record).was(), None);
    let added = add_ok(&library, b"hello").await;
    assert_eq!(added.bytes(), BytesWrite::Written);
    assert!(is_stored(added.record()));
}

#[tokio::test]
async fn corrupt_bytes_after_a_removal_are_set_aside_and_the_document_stays_removed() {
    let memory = memory();
    let id = id_of(b"hello");
    let library = library_at(&memory, 1000);
    add_ok(&library, b"hello").await;
    library
        .remove(&id, reason(), actor())
        .await
        .expect("removed");
    put_bytes(&memory, &id, SAME_LENGTH).await;

    let report = run(&library, Level::Content, yes()).await;
    let (corruption, attempt) = set_aside_line(&report, &id);
    assert!(matches!(attempt, Attempt::Moved));
    assert!(matches!(corruption.was(), Content::Removed(_)));

    let record = library.record(&id).await.expect("read");
    assert!(is_removed(&record));
    assert_eq!(record.set_asides().len(), 1);
    assert!(matches!(
        library
            .remove(&id, reason(), actor())
            .await
            .expect("answered"),
        Removed::NothingToRemove(_)
    ));
}

#[tokio::test]
async fn set_aside_leaves_every_other_finding_alone() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    let healthy = id_of(b"hello");
    add_ok(&library, b"hello").await;
    let missing = id_of(b"missing");
    add_ok(&library, b"missing").await;
    memory.delete_bytes(&missing).await.expect("deleted");
    let unrecorded = id_of(b"unrecorded");
    memory
        .create_bytes(&unrecorded, Bytes::from_static(b"unrecorded"))
        .await
        .expect("created");
    let before = (
        entry_count(&memory, &healthy).await,
        entry_count(&memory, &missing).await,
        entry_count(&memory, &unrecorded).await,
    );

    let report = run(&library, Level::Content, yes()).await;
    assert!(
        report
            .lines()
            .iter()
            .all(|line| matches!(line, Line::Found { .. }))
    );
    assert_eq!(report.counts().set_aside_tried, 0);
    assert_eq!(
        stored_bytes(&memory, &healthy).await,
        Some(Bytes::from_static(b"hello"))
    );
    assert_eq!(
        stored_bytes(&memory, &unrecorded).await,
        Some(Bytes::from_static(b"unrecorded"))
    );
    assert_eq!(
        (
            entry_count(&memory, &healthy).await,
            entry_count(&memory, &missing).await,
            entry_count(&memory, &unrecorded).await,
        ),
        before
    );
}

#[tokio::test]
async fn one_verify_reads_the_clock_once_and_dates_each_entry_after_what_was_read() {
    let memory = memory();
    // Three corrupt documents that nothing is recorded about: dated by the clock.
    let bare: Vec<DocumentId> = [&b"a"[..], b"b", b"c"].iter().map(|b| id_of(b)).collect();
    for id in &bare {
        put_bytes(&memory, id, b"zz").await;
    }
    // One whose record was written later than the clock says it is now.
    let later = id_of(b"hello");
    add_ok(&library_at(&memory, 5000), b"hello").await;
    put_bytes(&memory, &later, SAME_LENGTH).await;

    // The clock reads 1000, then 1010, and so on.
    let library = library_at(&memory, 1000);
    let report = run(&library, Level::Content, yes()).await;
    assert_eq!(report.counts().set_aside_tried, 4);
    for id in &bare {
        assert!(matches!(set_aside_line(&report, id).1, Attempt::Moved));
        let record = library.record(id).await.expect("read");
        assert_eq!(set_aside_note(&record).set_aside().at(), &at(1000));
    }
    let record = library.record(&later).await.expect("read");
    // After the last entry read, and not at the clock's time.
    assert_eq!(set_aside_note(&record).set_aside().at(), &at(5001));

    // The verify took one reading, so this call gets the next.
    let added = add_ok(&library, b"after").await;
    assert_eq!(added.record().additions()[0].at(), &at(1010));
}

#[tokio::test]
async fn nothing_is_moved_when_the_time_of_the_entry_cannot_be_made() {
    let memory = memory();
    let id = id_of(b"hello");
    append_added(&memory, &id, i64::MAX, 5).await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let before = entry_count(&memory, &id).await;

    let report = run(&library_at(&memory, 1000), Level::Content, yes()).await;
    match set_aside_line(&report, &id).1 {
        Attempt::NotTried(SetAsideError::Time(TimeError::Exhausted { last })) => {
            assert_eq!(last, &at(i64::MAX));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        stored_bytes(&memory, &id).await,
        Some(Bytes::from_static(SAME_LENGTH))
    );
    assert!(memory.set_aside_copies(&id).expect("listed").is_empty());
    assert_eq!(entry_count(&memory, &id).await, before);
}

#[tokio::test]
async fn bytes_written_again_after_they_were_read_are_not_moved() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let before = entry_count(&memory, &id).await;

    // Between the read and the move, the right bytes are written.
    let faults = Faults {
        rewrite_before_set_aside: Some(Bytes::from_static(b"hello")),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    let report = run(&library, Level::Content, yes()).await;
    assert!(matches!(set_aside_line(&report, &id).1, Attempt::Changed));
    assert_eq!(
        stored_bytes(&memory, &id).await,
        Some(Bytes::from_static(b"hello"))
    );
    assert!(memory.set_aside_copies(&id).expect("listed").is_empty());
    assert_eq!(entry_count(&memory, &id).await, before);
    assert_eq!(
        bytes_of(library.get(&id).await.expect("answered")),
        Bytes::from_static(b"hello")
    );
}

#[tokio::test]
async fn bytes_that_are_gone_when_the_move_comes_are_not_recorded_as_moved() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let before = entry_count(&memory, &id).await;

    let faults = Faults {
        delete_before_set_aside: true,
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    let report = run(&library, Level::Content, yes()).await;
    assert!(matches!(set_aside_line(&report, &id).1, Attempt::Gone));
    assert_eq!(stored_bytes(&memory, &id).await, None);
    assert!(memory.set_aside_copies(&id).expect("listed").is_empty());
    assert_eq!(entry_count(&memory, &id).await, before);
}

#[tokio::test]
async fn a_set_aside_that_fails_moves_nothing_and_writes_nothing() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let before = entry_count(&memory, &id).await;

    let fail_set_aside = Arc::new(AtomicBool::new(true));
    let faults = Faults {
        fail_set_aside: Arc::clone(&fail_set_aside),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    let report = run(&library, Level::Content, yes()).await;
    match set_aside_line(&report, &id).1 {
        Attempt::Indeterminate(error) => {
            assert_eq!(kind_of(error), LocationErrorKind::Unavailable);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(
        stored_bytes(&memory, &id).await,
        Some(Bytes::from_static(SAME_LENGTH))
    );
    assert_eq!(entry_count(&memory, &id).await, before);

    // The next verify, once the location answers, finds the same corrupt bytes
    // and sets them aside.
    fail_set_aside.store(false, Ordering::SeqCst);
    let report = run(&library, Level::Content, yes()).await;
    assert!(matches!(set_aside_line(&report, &id).1, Attempt::Moved));
}

#[tokio::test]
async fn bytes_moved_and_not_recorded_are_found_missing_and_add_restores_them() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let before = entry_count(&memory, &id).await;

    let fail_append = Arc::new(AtomicBool::new(true));
    let faults = Faults {
        fail_append: Arc::clone(&fail_append),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    let report = run(&library, Level::Content, yes()).await;
    match set_aside_line(&report, &id).1 {
        Attempt::MovedUnrecorded(error) => {
            assert_eq!(kind_of(error), LocationErrorKind::Unavailable);
        }
        other => panic!("unexpected {other:?}"),
    }
    // The bytes were moved, not deleted, and the record is as it was.
    assert_eq!(stored_bytes(&memory, &id).await, None);
    assert_eq!(memory.set_aside_copies(&id).expect("listed").len(), 1);
    assert_eq!(entry_count(&memory, &id).await, before);

    // The next verify finds the document missing, and add restores it.
    fail_append.store(false, Ordering::SeqCst);
    let report = run(&library, Level::Content, SetAside::No).await;
    assert!(matches!(
        read_finding(&report, &id),
        ReadFinding::Absent(Absence::Missing(_))
    ));
    let added = add_ok(&library, b"hello").await;
    assert_eq!(added.bytes(), BytesWrite::Written);
    let report = run(&library, Level::Content, SetAside::No).await;
    assert_eq!(read_finding(&report, &id), &ReadFinding::Healthy(()));
}

// -- a document that cannot be checked --

#[tokio::test]
async fn a_document_that_cannot_be_read_is_unchecked_and_the_others_are_still_checked() {
    let memory = memory();
    let good = id_of(b"hello");
    let bad = id_of(b"other");
    let library = library_at(&memory, 1000);
    add_ok(&library, b"hello").await;
    add_ok(&library, b"other").await;

    for level in [Level::Content, Level::Exists] {
        let faults = Faults {
            fail_observing: Some(bad.clone()),
            ..Faults::default()
        };
        let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
        let report = run(&library, level, yes()).await;
        match line(&report, &bad) {
            Line::Unchecked {
                error: VerifyItemError::Location(error),
                ..
            } => assert_eq!(kind_of(error), LocationErrorKind::Unavailable),
            other => panic!("unexpected {other:?}"),
        }
        let counts = report.counts();
        assert_eq!(counts.unchecked, 1);
        assert_eq!(counts.healthy, 1);
        assert_eq!(counts.total(), 2);
        assert!(matches!(line(&report, &good), Line::Found { .. }));
    }
}

#[tokio::test]
async fn a_document_whose_digest_is_not_computed_is_unchecked_and_the_others_are_still_checked() {
    let memory = memory();
    let good = id_of(b"hello");
    let poisoned = id_of(b"poison");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    memory
        .create_bytes(&poisoned, Bytes::from_static(b"poison"))
        .await
        .expect("created");

    let library = Library::new(
        TestLocation {
            inner: Arc::clone(&memory),
            faults: Faults::default(),
            created: AtomicBool::new(false),
        },
        SteppedClock::new(2000, 10),
        PoisonedDigester {
            poison: Bytes::from_static(b"poison"),
        },
    );
    let report = library
        .verify(Level::Content, yes())
        .await
        .expect("verified");
    assert!(matches!(
        line(&report, &poisoned),
        Line::Unchecked {
            error: VerifyItemError::Digest(_),
            ..
        }
    ));
    assert_eq!(read_finding(&report, &good), &ReadFinding::Healthy(()));
    // A size needs no hash.
    let report = library
        .verify(Level::Exists, SetAside::No)
        .await
        .expect("verified");
    assert_eq!(
        size_finding(&report, &poisoned),
        &SizeFinding::Unexpected(Unexpected::Unrecorded)
    );
}

#[tokio::test]
async fn a_location_that_cannot_list_fails_the_verify() {
    let memory = memory();
    let fail_documents = Arc::new(AtomicBool::new(true));
    let faults = Faults {
        fail_documents: Arc::clone(&fail_documents),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(1000, 10));
    match library.verify(Level::Content, SetAside::No).await {
        Err(VerifyError::Location(error)) => {
            assert_eq!(kind_of(&error), LocationErrorKind::Unavailable);
        }
        other => panic!("unexpected {other:?}"),
    }
    fail_documents.store(false, Ordering::SeqCst);
    assert!(
        library
            .verify(Level::Content, SetAside::No)
            .await
            .expect("verified")
            .lines()
            .is_empty()
    );
}

#[tokio::test]
async fn a_document_that_changes_once_while_it_is_checked_is_checked_again() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    let faults = Faults {
        churn: Arc::new(AtomicUsize::new(1)),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    for level in [Level::Content, Level::Exists] {
        let report = run(&library, level, SetAside::No).await;
        assert!(matches!(line(&report, &id), Line::Found { .. }));
        // The churn is spent by the first observation: that one was repeated
        // and found the document as it is.
    }
    let report = run(&library, Level::Content, SetAside::No).await;
    assert_eq!(read_finding(&report, &id), &ReadFinding::Healthy(()));
}

#[tokio::test]
async fn a_document_that_keeps_changing_is_unchecked_and_nothing_is_moved() {
    let memory = memory();
    let id = id_of(b"hello");
    add_ok(&library_at(&memory, 1000), b"hello").await;
    put_bytes(&memory, &id, SAME_LENGTH).await;
    let faults = Faults {
        churn: Arc::new(AtomicUsize::new(100)),
        ..Faults::default()
    };
    let library = library_with(&memory, faults, SteppedClock::new(2000, 10));
    let report = run(&library, Level::Content, yes()).await;
    assert!(matches!(
        line(&report, &id),
        Line::Unchecked {
            error: VerifyItemError::Changing,
            ..
        }
    ));
    assert_eq!(report.counts().unchecked, 1);
    assert_eq!(
        stored_bytes(&memory, &id).await,
        Some(Bytes::from_static(SAME_LENGTH))
    );
    assert!(memory.set_aside_copies(&id).expect("listed").is_empty());
}

#[tokio::test]
async fn every_line_of_a_mixed_report_is_counted_once() {
    let memory = memory();
    let library = library_at(&memory, 1000);
    add_ok(&library, b"hello").await;
    add_ok(&library, b"missing").await;
    memory
        .delete_bytes(&id_of(b"missing"))
        .await
        .expect("deleted");
    add_ok(&library, b"corrupt").await;
    put_bytes(&memory, &id_of(b"corrupt"), b"corrupt!").await;
    memory
        .create_bytes(&id_of(b"unrecorded"), Bytes::from_static(b"unrecorded"))
        .await
        .expect("created");
    add_ok(&library, b"removed").await;
    library
        .remove(&id_of(b"removed"), reason(), actor())
        .await
        .expect("removed");

    let report = run(&library, Level::Content, SetAside::No).await;
    let counts = report.counts();
    assert_eq!(counts.healthy, 1);
    assert_eq!(counts.missing, 1);
    assert_eq!(counts.corrupt, 1);
    assert_eq!(counts.unexpected, 1);
    assert_eq!(counts.not_stored, 1);
    assert_eq!(counts.total(), 5);
    assert_eq!(counts.total(), report.lines().len());

    let report = run(&library, Level::Content, yes()).await;
    let counts = report.counts();
    assert_eq!(counts.corrupt, 0);
    assert_eq!(counts.set_aside_tried, 1);
    assert_eq!(counts.total(), report.lines().len());
}

// ---- the future of add is Send ----

#[test]
fn the_future_of_add_can_be_sent_to_another_thread() {
    fn assert_send<T: Send>(_: &T) {}
    let library = library_at(&memory(), 1000);
    let future = library.add(
        upload(b"hello"),
        media_type(),
        None,
        Origin::ByHand,
        actor(),
    );
    assert_send(&future);
}
