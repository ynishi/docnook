//! The tests of [`B2Location`]: the contract of the port, run against the
//! stand-in of a bucket that keeps versions and has no conditional write; the
//! locks of one prefix; what the adapter leaves when a call stops midway; and
//! what it does when the place is not as it needs.
//!
//! Each test of the contract has the name of the function of
//! `docnook-location-tests` that it runs, so that a verification of the shelf
//! can pin it.

use std::time::{Duration, Instant};

use bytes::Bytes;
use docnook_core::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Version,
};
use docnook_core::domain::{
    Actor, Addition, ByteSize, DocumentId, Entry, EntryKind, MediaType, Timestamp,
};
use docnook_location_tests::{self as contract, AsideRead, Checked};

use super::*;
use crate::fake_s3::{BUCKET, FakeS3, Fault, Flavor};
use crate::form::Prefix;

impl AsideRead for B2Location {
    async fn aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<Option<Bytes>, LocationError> {
        match self
            .store
            .get(&self.store.keys().aside(id, version), None)
            .await
        {
            Ok(read) => Ok(Some(read.bytes)),
            Err(settled) if settled.reply() == Reply::NotFound => Ok(None),
            Err(settled) => Err(settled.into_error()),
        }
    }
}

struct Rig {
    fake: FakeS3,
    location: B2Location,
    /// Another value connected to the same prefix, as a second part of the
    /// same process would make.
    second: B2Location,
}

const LOCK_WAIT: Duration = Duration::from_secs(30);

async fn connect(fake: &FakeS3, timeouts: Timeouts, lock_wait: Duration) -> B2Location {
    B2Location::connect(fake.place("space/"), timeouts, lock_wait, OneWriter)
        .await
        .expect("a bucket that keeps versions")
}

async fn rig_with(timeouts: Timeouts, lock_wait: Duration) -> Rig {
    let fake = FakeS3::start(Flavor::B2).await;
    let location = connect(&fake, timeouts, lock_wait).await;
    let second = connect(&fake, timeouts, lock_wait).await;
    Rig {
        fake,
        location,
        second,
    }
}

async fn rig() -> Rig {
    rig_with(Timeouts::default(), LOCK_WAIT).await
}

fn id(n: u8) -> DocumentId {
    DocumentId::from_bytes([n; 32])
}

fn entry(document: u8, millis: i64) -> Entry {
    Entry::new(
        id(document),
        Timestamp::from_unix_millis(millis),
        Actor::new("tests").expect("valid actor"),
        EntryKind::Added(Addition::new(
            ByteSize::new(1),
            MediaType::new("text/plain").expect("valid media type"),
            None,
        )),
    )
    .expect("well formed")
}

fn bytes_key(i: u8) -> String {
    format!("space/bytes/{}", hex::encode([i; 32]))
}

fn aside_key(i: u8, version: &Version) -> String {
    format!(
        "space/aside/{}/{}",
        hex::encode([i; 32]),
        hex::encode(version.as_bytes())
    )
}

async fn created(rig: &Rig, i: u8, content: &'static [u8]) -> Version {
    assert_eq!(
        rig.location
            .create_bytes(&id(i), Bytes::from_static(content))
            .await
            .expect("created"),
        Created::Created
    );
    rig.location
        .bytes(&id(i))
        .await
        .expect("read")
        .expect("bytes are there")
        .version()
        .clone()
}

// ---- the contract ----

#[tokio::test]
async fn g0_read_after_write() -> Checked {
    contract::g0_read_after_write(&rig().await.location).await
}

#[tokio::test]
async fn g0_read_after_write_through() -> Checked {
    let rig = rig().await;
    contract::g0_read_after_write_through(&rig.location, &rig.second).await
}

#[tokio::test]
async fn c1_created_bytes_can_be_read() -> Checked {
    contract::c1_created_bytes_can_be_read(&rig().await.location).await
}

#[tokio::test]
async fn c2_earlier_bytes_are_kept() -> Checked {
    contract::c2_earlier_bytes_are_kept(&rig().await.location).await
}

#[tokio::test]
async fn c3_created_only_when_nothing_was_there() -> Checked {
    contract::c3_created_only_when_nothing_was_there(&rig().await.location).await
}

#[tokio::test]
async fn c3_concurrent_creates_have_one_winner() -> Checked {
    contract::c3_concurrent_creates_have_one_winner(&rig().await.location).await
}

#[tokio::test]
async fn c4_the_content_is_not_looked_at() -> Checked {
    contract::c4_the_content_is_not_looked_at(&rig().await.location).await
}

#[tokio::test]
async fn b1_bytes_and_version_are_of_one_object() -> Checked {
    contract::b1_bytes_and_version_are_of_one_object(&rig().await.location).await
}

#[tokio::test]
async fn b2_the_same_version_is_the_same_bytes() -> Checked {
    contract::b2_the_same_version_is_the_same_bytes(&rig().await.location).await
}

#[tokio::test]
async fn size_is_the_length_of_the_bytes() -> Checked {
    contract::size_is_the_length_of_the_bytes(&rig().await.location).await
}

#[tokio::test]
async fn v1_other_content_has_another_version() -> Checked {
    contract::v1_other_content_has_another_version(&rig().await.location).await
}

#[tokio::test]
async fn v3_the_version_stays_until_written_again() -> Checked {
    contract::v3_the_version_stays_until_written_again(&rig().await.location).await
}

#[tokio::test]
async fn s1_other_content_is_not_taken_off() -> Checked {
    contract::s1_other_content_is_not_taken_off(&rig().await.location).await
}

#[tokio::test]
async fn s1_the_same_content_is_taken_off_or_left() -> Checked {
    contract::s1_the_same_content_is_taken_off_or_left(&rig().await.location).await
}

#[tokio::test]
async fn s2_what_is_taken_off_is_kept_whole() -> Checked {
    contract::s2_what_is_taken_off_is_kept_whole(&rig().await.location).await
}

#[tokio::test]
async fn s3_moved_takes_the_bytes_off_the_name() -> Checked {
    contract::s3_moved_takes_the_bytes_off_the_name(&rig().await.location).await
}

#[tokio::test]
async fn s4_changed_and_gone_say_what_the_name_holds() -> Checked {
    contract::s4_changed_and_gone_say_what_the_name_holds(&rig().await.location).await
}

#[tokio::test]
async fn s5_one_of_concurrent_set_asides_moves() -> Checked {
    contract::s5_one_of_concurrent_set_asides_moves(&rig().await.location).await
}

#[tokio::test]
async fn s6_the_name_does_not_hold_the_bytes_after_a_set_aside() -> Checked {
    contract::s6_the_name_does_not_hold_the_bytes_after_a_set_aside(&rig().await.location).await
}

#[tokio::test]
async fn s6_concurrent_set_asides_all_leave_the_name_clear() -> Checked {
    contract::s6_concurrent_set_asides_all_leave_the_name_clear(&rig().await.location).await
}

#[tokio::test]
async fn x1_aside_reads_what_was_put() -> Checked {
    contract::x1_aside_reads_what_was_put(&rig().await.location).await
}

#[tokio::test]
async fn x2_reading_aside_changes_nothing() -> Checked {
    contract::x2_reading_aside_changes_nothing(&rig().await.location).await
}

#[tokio::test]
async fn d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside() -> Checked {
    contract::d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside(&rig().await.location).await
}

#[tokio::test]
async fn d2_deleting_nothing_succeeds() -> Checked {
    contract::d2_deleting_nothing_succeeds(&rig().await.location).await
}

#[tokio::test]
async fn a1_an_appended_entry_is_read() -> Checked {
    contract::a1_an_appended_entry_is_read(&rig().await.location).await
}

#[tokio::test]
async fn a2_appending_keeps_what_is_stored() -> Checked {
    contract::a2_appending_keeps_what_is_stored(&rig().await.location).await
}

#[tokio::test]
async fn a2_concurrent_appends_all_stay() -> Checked {
    contract::a2_concurrent_appends_all_stay(&rig().await.location).await
}

// ---- the locks of a prefix ----

#[tokio::test]
async fn two_values_connected_to_the_same_prefix_serialize_their_creates() {
    let rig = rig().await;
    let i = id(1);
    let (a, b, c, d) = tokio::join!(
        rig.location.create_bytes(&i, Bytes::from_static(b"one")),
        rig.second.create_bytes(&i, Bytes::from_static(b"two")),
        rig.location.create_bytes(&i, Bytes::from_static(b"three")),
        rig.second.create_bytes(&i, Bytes::from_static(b"four")),
    );
    let answers: Vec<Created> = [a, b, c, d]
        .into_iter()
        .map(|answer| answer.expect("answered"))
        .collect();
    assert_eq!(
        answers
            .iter()
            .filter(|answer| **answer == Created::Created)
            .count(),
        1,
        "{answers:?}"
    );
    // One write, one version.
    assert_eq!(rig.fake.kept(&bytes_key(1)), 1);
}

#[tokio::test]
async fn two_values_connected_to_the_same_prefix_serialize_their_set_asides() {
    let rig = rig().await;
    let version = created(&rig, 1, b"contested").await;
    let i = id(1);
    let (a, b, c, d) = tokio::join!(
        rig.location.set_aside(&i, &version),
        rig.second.set_aside(&i, &version),
        rig.location.set_aside(&i, &version),
        rig.second.set_aside(&i, &version),
    );
    let outcomes: Vec<SetAsideOutcome> = [a, b, c, d]
        .into_iter()
        .map(|outcome| outcome.expect("answered"))
        .collect();
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == SetAsideOutcome::Moved)
            .count(),
        1,
        "{outcomes:?}"
    );
    assert!(
        outcomes
            .iter()
            .all(|o| matches!(o, SetAsideOutcome::Moved | SetAsideOutcome::Gone))
    );
    assert_eq!(rig.fake.object(&bytes_key(1)), None);
    assert_eq!(
        rig.fake.object(&aside_key(1, &version)),
        Some(Bytes::from_static(b"contested"))
    );
}

#[test]
fn an_endpoint_is_compared_in_its_normal_form() {
    for same in [
        ("https://host", "https://HOST/"),
        ("https://host", "HTTPS://host:443"),
        ("http://host:80/", "http://Host"),
        ("https://host/a/b", "https://host/a/b/"),
        ("not a url", "not a url/"),
    ] {
        assert_eq!(endpoint_key(same.0), endpoint_key(same.1), "{same:?}");
    }
    for other in [
        ("https://host", "http://host"),
        ("https://host", "https://host:8443"),
        ("https://host/a", "https://host/A"),
        ("https://host/a", "https://host"),
    ] {
        assert_ne!(endpoint_key(other.0), endpoint_key(other.1), "{other:?}");
    }
}

#[tokio::test]
async fn two_spellings_of_one_endpoint_share_the_locks_and_serialize_creates() {
    let fake = FakeS3::start(Flavor::B2).await;
    let plain = fake.endpoint();
    let slashed = format!("{plain}/");
    let connect_at = |endpoint: String| {
        let place = fake.place("space/").with_endpoint(endpoint);
        async move {
            B2Location::connect(place, Timeouts::default(), LOCK_WAIT, OneWriter)
                .await
                .expect("a bucket that keeps versions")
        }
    };
    let a = connect_at(plain).await;
    let b = connect_at(slashed).await;
    assert!(Arc::ptr_eq(&a.stripes, &b.stripes));
    let i = id(1);
    let (w, x, y, z) = tokio::join!(
        a.create_bytes(&i, Bytes::from_static(b"one")),
        b.create_bytes(&i, Bytes::from_static(b"two")),
        a.create_bytes(&i, Bytes::from_static(b"three")),
        b.create_bytes(&i, Bytes::from_static(b"four")),
    );
    let answers: Vec<Created> = [w, x, y, z]
        .into_iter()
        .map(|answer| answer.expect("answered"))
        .collect();
    assert_eq!(
        answers.iter().filter(|a| **a == Created::Created).count(),
        1,
        "{answers:?}"
    );
    assert_eq!(fake.kept(&bytes_key(1)), 1);
}

#[tokio::test]
async fn the_locks_of_a_prefix_are_shared_and_those_of_other_places_are_not() {
    let writers = Writers::new();
    let place = |endpoint: &str, bucket: &str, prefix: &str| {
        Place::new("us-east-1", bucket, Prefix::new(prefix).expect("a prefix"))
            .with_endpoint(endpoint)
    };
    let one = writers.stripes(&place("http://a", "b", "p/"));
    assert!(Arc::ptr_eq(
        &one,
        &writers.stripes(&place("http://a", "b", "p/"))
    ));
    assert!(!Arc::ptr_eq(
        &one,
        &writers.stripes(&place("http://a", "b", "q/"))
    ));
    assert!(!Arc::ptr_eq(
        &one,
        &writers.stripes(&place("http://a", "c", "p/"))
    ));
    assert!(!Arc::ptr_eq(
        &one,
        &writers.stripes(&place("http://z", "b", "p/"))
    ));
    // Their number is fixed, whatever ids are written.
    assert_eq!(one.locks.len(), STRIPES);
    // The ids that differ in the first byte do not share a lock; those that
    // agree do.
    assert!(!std::ptr::eq(one.of(&id(1)), one.of(&id(2))));
    let mut same = [1u8; 32];
    same[31] = 9;
    assert!(std::ptr::eq(
        one.of(&id(1)),
        one.of(&DocumentId::from_bytes(same))
    ));
}

#[tokio::test]
async fn a_call_waits_for_the_lock_of_its_id_only_as_long_as_it_may() {
    let rig = rig_with(Timeouts::default(), Duration::from_millis(150)).await;
    let before = rig.fake.requests().len();
    let held = rig.location.stripes.of(&id(1)).lock().await;
    let started = Instant::now();
    let error = rig
        .second
        .create_bytes(&id(1), Bytes::from_static(b"x"))
        .await
        .expect_err("the lock was not free");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert!(started.elapsed() < Duration::from_secs(10));
    // The same for the other two calls that take the lock, and nothing was sent.
    rig.second
        .set_aside(&id(1), &Version::new(Bytes::from_static(b"v")))
        .await
        .expect_err("the lock was not free");
    rig.second
        .delete_bytes(&id(1))
        .await
        .expect_err("the lock was not free");
    assert_eq!(rig.fake.requests().len(), before);
    assert!(rig.fake.keys().is_empty());
    // Another id picks another lock and is not held up; reads take none.
    assert_eq!(
        rig.second
            .create_bytes(&id(2), Bytes::from_static(b"y"))
            .await
            .expect("another lock"),
        Created::Created
    );
    assert!(rig.second.bytes(&id(1)).await.expect("read").is_none());
    drop(held);
    assert_eq!(
        rig.second
            .create_bytes(&id(1), Bytes::from_static(b"x"))
            .await
            .expect("the lock is free"),
        Created::Created
    );
}

// ---- what is stored, and what is asked of the place ----

#[tokio::test]
async fn no_request_asks_for_a_condition_and_a_version_is_deleted_by_its_id() {
    let rig = rig().await;
    let before = rig.fake.requests().len();
    let version = created(&rig, 1, b"bytes").await;
    rig.location.append(&entry(1, 1)).await.expect("appended");
    rig.location
        .set_aside(&id(1), &version)
        .await
        .expect("moved");
    created(&rig, 2, b"more").await;
    rig.location.delete_bytes(&id(2)).await.expect("deleted");
    for request in &rig.fake.requests()[before..] {
        for header in [
            "if-none-match",
            "if-match",
            "x-amz-copy-source",
            "x-amz-copy-source-if-match",
        ] {
            assert_eq!(
                request.header(header),
                None,
                "{} {}",
                request.method,
                header
            );
        }
        if request.method == "DELETE" {
            assert!(
                request.param("versionId").is_some(),
                "a delete names the version: {}",
                request.key
            );
        }
    }
}

#[tokio::test]
async fn the_version_is_the_id_of_the_version_the_place_gave() {
    let rig = rig().await;
    let first = created(&rig, 1, b"same").await;
    rig.location.delete_bytes(&id(1)).await.expect("deleted");
    let second = created(&rig, 1, b"same").await;
    // The same content written again is another version (S1 allows `Changed`).
    assert_ne!(first, second);
    assert_eq!(
        rig.location
            .set_aside(&id(1), &first)
            .await
            .expect("answered"),
        SetAsideOutcome::Changed
    );
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"same"))
    );
}

// ---- a call that stops midway (G3) ----

#[tokio::test]
async fn a_create_that_stops_leaves_nothing_or_the_bytes_that_were_passed() {
    let rig = rig().await;
    // The calls are a HeadObject and a PutObject.
    rig.fake.inject(2, Fault::Before);
    rig.location
        .create_bytes(&id(1), Bytes::from_static(b"passed"))
        .await
        .expect_err("the call stopped");
    assert_eq!(rig.fake.object(&bytes_key(1)), None);
    assert_eq!(
        rig.location
            .create_bytes(&id(1), Bytes::from_static(b"passed"))
            .await
            .expect("created"),
        Created::Created
    );

    rig.fake.inject(2, Fault::After);
    rig.location
        .create_bytes(&id(2), Bytes::from_static(b"passed"))
        .await
        .expect_err("the answer was lost");
    assert_eq!(
        rig.fake.object(&bytes_key(2)),
        Some(Bytes::from_static(b"passed"))
    );
    assert_eq!(rig.fake.kept(&bytes_key(2)), 1);
    // What a later call finds is the bytes that were passed, and they are not
    // replaced (C2): it writes nothing.
    assert_eq!(
        rig.location
            .create_bytes(&id(2), Bytes::from_static(b"other"))
            .await
            .expect("answered"),
        Created::AlreadyExists
    );
    assert_eq!(
        rig.fake.object(&bytes_key(2)),
        Some(Bytes::from_static(b"passed"))
    );
    assert_eq!(rig.fake.kept(&bytes_key(2)), 1);
}

#[tokio::test]
async fn a_set_aside_that_stops_after_the_aside_key_is_written_is_finished_by_the_next_call() {
    // The calls: HeadObject, GetObject, HeadObject of the aside key, PutObject
    // of it, DeleteObject of the version.
    for (nth, fault) in [(4, Fault::After), (5, Fault::Before)] {
        let rig = rig().await;
        let version = created(&rig, 1, b"corrupt").await;
        rig.fake.inject(nth, fault);
        let error = rig
            .location
            .set_aside(&id(1), &version)
            .await
            .expect_err("the call stopped");
        assert_eq!(error.kind(), LocationErrorKind::Unavailable);
        // The bytes are under the name and under the aside key, never in neither.
        assert_eq!(
            rig.fake.object(&bytes_key(1)),
            Some(Bytes::from_static(b"corrupt")),
            "{fault:?}"
        );
        assert_eq!(
            rig.fake.object(&aside_key(1, &version)),
            Some(Bytes::from_static(b"corrupt")),
            "{fault:?}"
        );
        // The next call finds the aside key, writes nothing over it, and takes
        // the bytes off the name.
        assert_eq!(
            rig.location
                .set_aside(&id(1), &version)
                .await
                .expect("finished"),
            SetAsideOutcome::Moved
        );
        assert_eq!(rig.fake.object(&bytes_key(1)), None);
        assert_eq!(
            rig.fake.object(&aside_key(1, &version)),
            Some(Bytes::from_static(b"corrupt"))
        );
        assert_eq!(rig.fake.kept(&aside_key(1, &version)), 1);
    }
}

#[tokio::test]
async fn a_set_aside_that_stops_before_the_aside_key_is_written_leaves_the_bytes_on_the_name() {
    let rig = rig().await;
    let version = created(&rig, 1, b"corrupt").await;
    rig.fake.inject(4, Fault::Before);
    rig.location
        .set_aside(&id(1), &version)
        .await
        .expect_err("the call stopped");
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"corrupt"))
    );
    assert_eq!(rig.fake.object(&aside_key(1, &version)), None);
    assert_eq!(
        rig.location
            .set_aside(&id(1), &version)
            .await
            .expect("finished"),
        SetAsideOutcome::Moved
    );
}

#[tokio::test]
async fn a_set_aside_that_stops_after_the_delete_leaves_the_bytes_kept() {
    let rig = rig().await;
    let version = created(&rig, 1, b"corrupt").await;
    rig.fake.inject(5, Fault::After);
    rig.location
        .set_aside(&id(1), &version)
        .await
        .expect_err("the answer was lost");
    assert_eq!(rig.fake.object(&bytes_key(1)), None);
    assert_eq!(
        rig.location.aside(&id(1), &version).await.expect("read"),
        Some(Bytes::from_static(b"corrupt"))
    );
    assert_eq!(
        rig.location
            .set_aside(&id(1), &version)
            .await
            .expect("answered"),
        SetAsideOutcome::Gone
    );
}

#[tokio::test]
async fn a_delete_of_every_version_that_stops_leaves_the_newest_bytes_until_the_last_step() {
    // Three versions of a key; the place lists them oldest first. The calls:
    // a HeadObject, two pages of the list, two DeleteObjects of the older
    // versions, and the DeleteObject of the newest.
    for (nth, fault, still_there) in [
        (4, Fault::Before, true),
        (5, Fault::After, true),
        (6, Fault::Before, true),
        (6, Fault::After, false),
    ] {
        let rig = rig().await;
        for content in [&b"oldest"[..], b"older", b"newest"] {
            rig.fake.plant(&bytes_key(1), content);
        }
        rig.fake.inject(nth, fault);
        rig.location
            .delete_bytes(&id(1))
            .await
            .expect_err("the call stopped");
        let read = rig.location.bytes(&id(1)).await.expect("read");
        // Until the newest version goes, what is read is the newest bytes.
        assert_eq!(
            read.map(|stored| stored.bytes().clone()),
            still_there.then(|| Bytes::from_static(b"newest")),
            "{nth} {fault:?}"
        );
        rig.location
            .delete_bytes(&id(1))
            .await
            .expect("finished by the next call");
        assert_eq!(rig.fake.kept(&bytes_key(1)), 0, "{nth} {fault:?}");
        assert!(rig.location.bytes(&id(1)).await.expect("read").is_none());
    }
}

#[tokio::test]
async fn a_delete_takes_every_version_and_delete_marker_whatever_order_they_are_listed_in() {
    let rig = rig().await;
    for content in [&b"one"[..], b"two", b"three", b"four"] {
        rig.fake.plant(&bytes_key(1), content);
    }
    rig.fake.mark_deleted(&bytes_key(1));
    rig.fake.plant(&bytes_key(1), b"five");
    rig.fake.mark_deleted(&bytes_key(1));
    // A delete marker on top: the name reads as nothing, and may be created.
    assert!(rig.location.bytes(&id(1)).await.expect("read").is_none());
    assert!(
        !rig.location
            .documents()
            .await
            .expect("listed")
            .contains(&id(1))
    );
    rig.location.delete_bytes(&id(1)).await.expect("deleted");
    assert_eq!(rig.fake.kept(&bytes_key(1)), 0);
    // Other keys that start with the same text are not touched.
    rig.fake.plant(&format!("{}x", bytes_key(1)), b"neighbour");
    rig.location.delete_bytes(&id(1)).await.expect("again");
    assert_eq!(rig.fake.kept(&format!("{}x", bytes_key(1))), 1);
}

#[tokio::test]
async fn a_name_under_a_delete_marker_can_be_created_and_then_holds_one_live_version() {
    let rig = rig().await;
    rig.fake.plant(&bytes_key(1), b"old");
    rig.fake.mark_deleted(&bytes_key(1));
    assert_eq!(
        rig.location
            .create_bytes(&id(1), Bytes::from_static(b"new"))
            .await
            .expect("created"),
        Created::Created
    );
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"new"))
    );
    rig.location.delete_bytes(&id(1)).await.expect("deleted");
    assert_eq!(rig.fake.kept(&bytes_key(1)), 0);
}

#[tokio::test]
async fn an_append_that_stops_stores_the_entry_or_not_and_a_repeat_is_one_item() {
    let rig = rig().await;
    rig.fake.inject(1, Fault::Before);
    rig.location
        .append(&entry(1, 1))
        .await
        .expect_err("the call stopped");
    assert!(rig.location.entries(&id(1)).await.expect("read").is_empty());
    rig.fake.inject(1, Fault::After);
    rig.location
        .append(&entry(1, 1))
        .await
        .expect_err("the answer was lost");
    rig.location
        .append(&entry(1, 1))
        .await
        .expect("appended again");
    // The same key was written twice: two versions of one item, read once.
    assert_eq!(rig.location.entries(&id(1)).await.expect("read").len(), 1);
}

#[tokio::test]
async fn a_place_that_does_not_answer_ends_the_call_as_unavailable() {
    let rig = rig_with(
        Timeouts::new(Duration::from_millis(300), Duration::from_millis(600)),
        LOCK_WAIT,
    )
    .await;
    rig.fake.inject(1, Fault::Stall);
    let started = Instant::now();
    let error = rig
        .location
        .bytes(&id(1))
        .await
        .expect_err("no answer in time");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert!(started.elapsed() < Duration::from_secs(10));
}

// ---- the construction condition ----

#[tokio::test]
async fn a_bucket_that_does_not_keep_versions_is_refused() {
    for status in [None, Some("Suspended")] {
        let fake = FakeS3::start(Flavor::B2).await;
        fake.report_versioning(status);
        let refused = B2Location::connect(
            fake.place("space/"),
            Timeouts::default(),
            LOCK_WAIT,
            OneWriter,
        )
        .await;
        assert!(
            matches!(refused, Err(ConnectError::VersionsNotKept)),
            "{status:?}"
        );
    }
}

#[tokio::test]
async fn a_bucket_that_keeps_versions_is_accepted() {
    let fake = FakeS3::start(Flavor::B2).await;
    fake.report_versioning(Some("Enabled"));
    assert!(
        B2Location::connect(
            fake.place("space/"),
            Timeouts::default(),
            LOCK_WAIT,
            OneWriter
        )
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn a_place_that_cannot_be_reached_is_reported_with_its_kind() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("address").port();
    drop(listener);
    let place = Place::new("us-east-1", BUCKET, Prefix::new("").expect("a prefix"))
        .with_endpoint(format!("http://127.0.0.1:{port}"))
        .with_credentials("test-key", "test-secret");
    match B2Location::connect(place, Timeouts::default(), LOCK_WAIT, OneWriter).await {
        Err(ConnectError::Place(error)) => {
            assert_eq!(error.kind(), LocationErrorKind::Unavailable);
        }
        other => panic!("expected the place to be unreachable, got {other:?}"),
    }
}
