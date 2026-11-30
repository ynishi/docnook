//! The use cases of `Library`, run over a `MemoryLocation` with a clock whose
//! readings the test chooses. Failures are injected by a type of this file that
//! wraps the location, so the adapter carries no method that exists only to
//! break it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use bytes::Bytes;
use docnook_core::app::{
    AddError, Added, BytesWrite, Clock, Created, Fetched, Library, LinkError, Location,
    LocationError, LocationErrorKind, RemoveError, Removed, Upload, Wrote,
};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Completeness, Conflict, Content, Decoded, DocumentId, Entry,
    EntryError, EntryKind, FileName, MediaType, Origin, Reason, Record, TimeError, Timestamp, Tool,
    Unreadable, UnreadableWhy, Uri,
};
use docnook_core::infra::{BlockingDigester, MemoryLocation};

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

    async fn bytes(&self, id: &DocumentId) -> Result<Option<Bytes>, LocationError> {
        let stored = self.inner.bytes(id).await?;
        match &self.faults.read_back_lie {
            Some(lie) if self.created.load(Ordering::SeqCst) => Ok(stored.map(|_| lie.clone())),
            _ => Ok(stored),
        }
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
        self.inner.append(entry).await
    }

    async fn entries(&self, id: &DocumentId) -> Result<Vec<Decoded>, LocationError> {
        let mut items = self.inner.entries(id).await?;
        items.extend(self.faults.extra_items.iter().cloned());
        Ok(items)
    }

    async fn documents(&self) -> Result<Vec<DocumentId>, LocationError> {
        self.inner.documents().await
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
    memory.bytes(id).await.expect("read")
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
    assert_eq!(
        library.get(&id_of(b"hello")).await.expect("answered"),
        Fetched::Bytes(Bytes::from_static(b"hello"))
    );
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
