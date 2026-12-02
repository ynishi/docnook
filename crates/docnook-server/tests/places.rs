//! `places`: what `Budgeted` makes of a refusal of the budget, as the use cases see
//! it; the name of a space; and what an add leaves when its read-back is refused.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use docnook_core::app::{
    AddError, BytesWrite, GetError, Library, Line, Location, LocationErrorKind, Upload,
    VerifyItemError, Wrote,
};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Content, DocumentId, Entry, EntryKind, Level, MediaType, Origin,
    Timestamp,
};
use docnook_core::infra::{BlockingDigester, MemoryLocation, SystemClock};
use docnook_server::budget::Budget;
use docnook_server::places::{Budgeted, Space, SpaceError};

const KIB: u64 = 1024;

type Counted = Library<Budgeted<MemoryLocation>, SystemClock, BlockingDigester>;

fn budget(kib: u64) -> Arc<Budget> {
    Arc::new(Budget::new(kib * KIB, Duration::from_millis(50)))
}

fn actor() -> Actor {
    Actor::new("someone").expect("actor")
}

fn added_entry(bytes: &[u8]) -> Entry {
    Entry::new(
        DocumentId::digest(bytes),
        Timestamp::from_unix_millis(1),
        actor(),
        EntryKind::Added(Addition::new(
            ByteSize::new(u64::try_from(bytes.len()).expect("small")),
            MediaType::new("text/plain").expect("media type"),
            None,
        )),
    )
    .expect("entry")
}

/// A library over memory that holds `bytes` as a stored document.
async fn holding(bytes: &[u8], budget: &Arc<Budget>) -> Counted {
    let location = MemoryLocation::new();
    location
        .create_bytes(&DocumentId::digest(bytes), Bytes::copy_from_slice(bytes))
        .await
        .expect("seeded");
    location.append(&added_entry(bytes)).await.expect("seeded");
    Library::new(
        Budgeted::new(location, Arc::clone(budget)),
        SystemClock,
        BlockingDigester,
    )
}

fn upload(bytes: &[u8]) -> Upload {
    Upload::new(
        DocumentId::digest(bytes),
        ByteSize::new(u64::try_from(bytes.len()).expect("small")),
        Bytes::copy_from_slice(bytes),
    )
}

async fn add_to(library: &Counted, bytes: &[u8]) -> Result<docnook_core::app::Added, AddError> {
    library
        .add(
            upload(bytes),
            MediaType::new("text/plain").expect("media type"),
            None,
            Origin::ByHand,
            actor(),
        )
        .await
}

#[tokio::test]
async fn a_get_over_the_budget_is_unavailable_and_bytes_longer_than_the_budget_are_other() {
    let bytes = vec![1_u8; 2 * 1024];
    let budget = budget(4);
    let library = holding(&bytes, &budget).await;

    // In use: the same call may succeed later.
    let hold = budget.take(4 * KIB).await.expect("all of it");
    let GetError::Location(busy) = library
        .get(&DocumentId::digest(&bytes))
        .await
        .expect_err("the memory is in use")
    else {
        panic!("a failure of the place");
    };
    assert_eq!(busy.kind(), LocationErrorKind::Unavailable);
    drop(hold);
    assert!(matches!(
        library.get(&DocumentId::digest(&bytes)).await,
        Ok(docnook_core::app::Fetched::Bytes { .. })
    ));

    // Longer than the whole budget: a limit of the server, not of the call.
    let long = vec![2_u8; 8 * 1024];
    let library = holding(&long, &budget).await;
    let GetError::Location(too_long) = library
        .get(&DocumentId::digest(&long))
        .await
        .expect_err("longer than the budget")
    else {
        panic!("a failure of the place");
    };
    assert_eq!(too_long.kind(), LocationErrorKind::Other);
    assert!(
        too_long
            .source()
            .is_some_and(|source| source.to_string().contains("longer than")),
        "{too_long:?}"
    );
}

#[tokio::test]
async fn a_verify_that_reads_over_the_budget_cannot_check_that_document_and_goes_on() {
    let bytes = vec![3_u8; 2 * 1024];
    let budget = budget(4);
    let library = holding(&bytes, &budget).await;
    let hold = budget.take(4 * KIB).await.expect("all of it");
    let report = library
        .verify(Level::Content, docnook_core::app::SetAside::No)
        .await
        .expect("the listing works");
    let [Line::Unchecked { error, .. }] = report.lines() else {
        panic!("one line, unchecked: {:?}", report.lines());
    };
    let VerifyItemError::Location(place) = error else {
        panic!("a failure of the place: {error:?}");
    };
    assert_eq!(place.kind(), LocationErrorKind::Unavailable);
    drop(hold);

    // The same document, at the level that asks only the size, takes no memory.
    let hold = budget.take(4 * KIB).await.expect("all of it");
    let report = library
        .verify(Level::Exists, docnook_core::app::SetAside::No)
        .await
        .expect("the listing works");
    assert!(
        matches!(report.lines(), [Line::Found { .. }]),
        "{:?}",
        report.lines()
    );
    drop(hold);
}

#[tokio::test]
async fn a_read_that_the_reservation_covers_takes_none_of_the_whole() {
    let bytes = vec![4_u8; 2 * 1024];
    let budget = budget(8);
    let library = holding(&bytes, &budget).await;
    let (body, reservation) = budget.reserve(2 * KIB).await.expect("twice 2 KiB");
    let free = budget.available();
    assert_eq!(free, 4 * KIB);

    let during = reservation
        .clone()
        .scope(async {
            let fetched = library
                .get(&DocumentId::digest(&bytes))
                .await
                .expect("read");
            // The bytes are held, and the whole has not been touched for them.
            (budget.available(), reservation.left(), fetched)
        })
        .await;
    assert_eq!(during.0, free);
    assert_eq!(during.1, 0);
    drop(during);
    // With the bytes gone, the reservation has its memory back.
    assert_eq!(reservation.left(), 2 * KIB);
    drop((body, reservation));
    assert_eq!(budget.available(), 8 * KIB);
}

#[tokio::test]
async fn an_add_whose_read_back_is_refused_leaves_bytes_without_an_entry_and_the_next_add_finishes_it()
 {
    let bytes = vec![6_u8; 1024];
    let budget = budget(4);
    let library: Counted = Library::new(
        Budgeted::new(MemoryLocation::new(), Arc::clone(&budget)),
        SystemClock,
        BlockingDigester,
    );

    // No reservation, and no memory: the first read finds nothing and takes none; the
    // read-back after the write asks for memory and is told to try again.
    let hold = budget.take(4 * KIB).await.expect("all of it");
    let AddError::Location(busy) = add_to(&library, &bytes).await.expect_err("refused") else {
        panic!("a failure of the place");
    };
    assert_eq!(busy.kind(), LocationErrorKind::Unavailable);
    let id = DocumentId::digest(&bytes);
    let record = library.record(&id).await.expect("the entries");
    assert_eq!(
        record.content(),
        &Content::Absent,
        "no entry says it was stored"
    );
    drop(hold);

    // The bytes are there, so the next add finds them intact and writes the entries.
    let done = add_to(&library, &bytes).await.expect("added");
    assert_eq!(done.bytes(), BytesWrite::AlreadyIntact);
    assert_eq!(done.wrote(), Wrote::AdditionAndOrigin);
}

#[tokio::test]
async fn an_add_under_its_reservation_reads_back_even_when_the_whole_is_in_use() {
    let bytes = vec![7_u8; 1024];
    let budget = budget(8);
    let library: Counted = Library::new(
        Budgeted::new(MemoryLocation::new(), Arc::clone(&budget)),
        SystemClock,
        BlockingDigester,
    );
    let (body, reservation) = budget.reserve(1024).await.expect("twice 1 KiB");
    let hold = budget.take(6 * KIB).await.expect("all the rest");
    assert_eq!(budget.available(), 0);

    let done = reservation
        .clone()
        .scope(add_to(&library, &bytes))
        .await
        .expect("added");
    assert_eq!(done.bytes(), BytesWrite::Written);
    assert_eq!(reservation.left(), KIB);
    drop((body, hold, reservation));
    assert_eq!(budget.available(), 8 * KIB);
}

#[test]
fn a_space_is_a_short_name_of_a_narrow_alphabet() {
    assert_eq!(Space::new("team-a1").expect("valid").as_str(), "team-a1");
    assert!(Space::new(&"a".repeat(63)).is_ok());
    assert_eq!(Space::new(""), Err(SpaceError::Empty));
    assert_eq!(
        Space::new(&"a".repeat(64)),
        Err(SpaceError::TooLong { found: 64 })
    );
    for bad in ["Team", "a_b", "a/b", "a b", "..", "é", "a.b"] {
        assert!(
            matches!(Space::new(bad), Err(SpaceError::Forbidden { .. })),
            "{bad}"
        );
    }
}
