//! The tests of [`GcsLocation`] that always run: the contract of the port against
//! the stand-in of the JSON API (`fake_gcs`), what the adapter leaves when a call
//! stops midway, the conditions it sends, and what it does when the bucket is not
//! as it needs. The same contract against an emulator, when one is named, is in
//! `emulator_tests`.
//!
//! Each test of the contract has the name of the function of
//! `docnook-location-tests` that it runs, so that a verification of the shelf
//! can pin it.

use std::time::Duration;

use bytes::Bytes;
use docnook_core::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Version,
};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Decoded, DocumentId, Entry, EntryKind, MediaType, Timestamp,
};
use docnook_location_tests::{self as contract, AsideRead, Checked};

use super::*;
use crate::fake_gcs::{BUCKET, FakeGcs};
use crate::fake_s3::Fault;

impl AsideRead for GcsLocation {
    async fn aside(
        &self,
        id: &DocumentId,
        version: &Version,
    ) -> Result<Option<Bytes>, LocationError> {
        match self.media(&self.keys.aside(id, version), None).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(settled) if settled.reply() == Reply::NotFound => Ok(None),
            Err(settled) => Err(settled.into_error()),
        }
    }
}

struct Rig {
    fake: FakeGcs,
    location: GcsLocation,
    /// Another value that points at the same place, as another process would.
    second: GcsLocation,
}

async fn rig_with(timeouts: Timeouts) -> Rig {
    let fake = FakeGcs::start().await;
    let location = GcsLocation::connect(fake.place("space/"), timeouts)
        .await
        .expect("a bucket without versions");
    let second = GcsLocation::connect(fake.place("space/"), timeouts)
        .await
        .expect("a bucket without versions");
    Rig {
        fake,
        location,
        second,
    }
}

async fn rig() -> Rig {
    rig_with(Timeouts::default()).await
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

// ---- what is stored ----

#[tokio::test]
async fn the_items_are_kept_under_the_keys_of_the_form() {
    let rig = rig().await;
    rig.location
        .create_bytes(&id(1), Bytes::from_static(b"kept"))
        .await
        .expect("created");
    rig.location.append(&entry(1, 1)).await.expect("appended");
    let names = rig.fake.names();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&bytes_key(1)));
    assert!(
        names
            .iter()
            .any(|name| name.starts_with(&format!("space/entries/{}/", hex::encode([1u8; 32]))))
    );
}

#[tokio::test]
async fn an_item_that_is_not_an_entry_is_read_as_unreadable_and_not_dropped() {
    let rig = rig().await;
    rig.location.append(&entry(1, 1)).await.expect("appended");
    let folder = format!("space/entries/{}/", hex::encode([1u8; 32]));
    rig.fake
        .plant(&format!("{folder}half.json"), b"{\"form\":1,");
    rig.fake.plant(&format!("{folder}other.txt"), b"");
    let items = rig.location.entries(&id(1)).await.expect("read");
    assert_eq!(items.len(), 3);
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(item, Decoded::Unreadable(_)))
            .count(),
        2
    );
    rig.fake.plant("space/stray", b"x");
    rig.fake.plant("elsewhere/bytes/x", b"x");
    assert_eq!(rig.location.documents().await.expect("listed"), vec![id(1)]);
}

#[tokio::test]
async fn documents_follow_every_page_of_the_list() {
    let rig = rig().await;
    for n in 1..=5u8 {
        rig.location
            .create_bytes(&id(n), Bytes::from_static(b"x"))
            .await
            .expect("created");
    }
    rig.location.append(&entry(2, 1)).await.expect("appended");
    rig.location.append(&entry(9, 1)).await.expect("appended");
    let mut listed = rig.location.documents().await.expect("listed");
    listed.sort();
    assert_eq!(listed, vec![id(1), id(2), id(3), id(4), id(5), id(9)]);
}

#[tokio::test]
async fn an_entry_that_cannot_be_written_is_refused_and_nothing_is_written() {
    let rig = rig().await;
    let bad = Entry::new(
        id(1),
        Timestamp::from_unix_millis(1),
        Actor::new("tests").expect("valid actor"),
        EntryKind::Unknown {
            kind: docnook_core::domain::UnknownKind::new("future").expect("valid kind"),
            payload: b"not json".to_vec(),
        },
    )
    .expect("well formed");
    let error = rig.location.append(&bad).await.expect_err("refused");
    assert_eq!(error.kind(), LocationErrorKind::Other);
    assert!(rig.fake.names().is_empty());
}

// ---- the conditions the adapter sends ----

fn param<'a>(request: &'a crate::fake_s3::Seen, name: &str) -> Option<&'a str> {
    request.param(name)
}

#[tokio::test]
async fn the_requests_carry_the_preconditions_the_guarantees_rest_on() {
    let rig = rig().await;
    let before = rig.fake.requests().len();
    let version = created(&rig, 1, b"bytes").await;
    rig.location.append(&entry(1, 1)).await.expect("appended");
    assert_eq!(
        rig.location
            .set_aside(&id(1), &version)
            .await
            .expect("moved"),
        SetAsideOutcome::Moved
    );
    let requests = rig.fake.requests();
    let sent = &requests[before..];
    let generation = std::str::from_utf8(version.as_bytes()).expect("digits");

    // A create and an append store only where nothing is.
    let uploads: Vec<_> = sent
        .iter()
        .filter(|r| r.method == "POST" && r.key.starts_with("upload/"))
        .collect();
    assert_eq!(uploads.len(), 2);
    for upload in &uploads {
        assert_eq!(
            param(upload, "ifGenerationMatch"),
            Some("0"),
            "{}",
            upload.key
        );
        assert_eq!(param(upload, "uploadType"), Some("media"));
    }
    // A set-aside rewrites from the generation that was read, to a name that must be free,
    // and calls again with the token the place gave.
    let rewrites: Vec<_> = sent
        .iter()
        .filter(|r| r.key.contains("/rewriteTo/"))
        .collect();
    assert_eq!(rewrites.len(), 2, "the stand-in takes two calls");
    for rewrite in &rewrites {
        assert_eq!(param(rewrite, "sourceGeneration"), Some(generation));
        assert_eq!(param(rewrite, "ifSourceGenerationMatch"), Some(generation));
        assert_eq!(param(rewrite, "ifGenerationMatch"), Some("0"));
    }
    assert_eq!(param(rewrites[0], "rewriteToken"), None);
    assert!(param(rewrites[1], "rewriteToken").is_some());
    // And deletes that generation, if it is still the live one.
    let delete = sent
        .iter()
        .find(|r| r.method == "DELETE")
        .expect("a delete");
    assert!(delete.key.ends_with(&bytes_key(1)), "{}", delete.key);
    assert_eq!(param(delete, "generation"), Some(generation));
    assert_eq!(param(delete, "ifGenerationMatch"), Some(generation));
}

#[tokio::test]
async fn a_generation_that_is_not_digits_is_an_error_and_is_not_put_in_a_url() {
    for odd in ["12a", "1&alt=json", "../x", "", " 1", "-1"] {
        let rig = rig().await;
        created(&rig, 1, b"bytes").await;
        rig.fake.report_generation(odd);
        let before = rig.fake.requests().len();
        let error = rig
            .location
            .bytes(&id(1))
            .await
            .expect_err("not a generation");
        assert_eq!(error.kind(), LocationErrorKind::Other, "{odd:?}");
        let text = std::error::Error::source(&error)
            .map(ToString::to_string)
            .unwrap_or_default();
        assert!(text.contains("is not made of digits"), "{odd:?}: {text}");
        assert!(text.contains(&format!("{odd:?}")), "{odd:?}: {text}");
        // Only the metadata was asked for: the value was not used to ask for the media.
        let requests = rig.fake.requests();
        assert_eq!(requests.len() - before, 1, "{odd:?}");
    }
}

#[tokio::test]
async fn a_read_asks_for_the_generation_the_metadata_gave() {
    let rig = rig().await;
    created(&rig, 1, b"bytes").await;
    let before = rig.fake.requests().len();
    rig.location.bytes(&id(1)).await.expect("read");
    let requests = rig.fake.requests();
    let sent = &requests[before..];
    assert_eq!(sent.len(), 2);
    assert_eq!(param(&sent[0], "alt"), None);
    assert_eq!(param(&sent[1], "alt"), Some("media"));
    let generation = rig.fake.generation(&bytes_key(1)).expect("live");
    assert_eq!(
        param(&sent[1], "generation"),
        Some(generation.to_string().as_str())
    );
}

#[tokio::test]
async fn an_anonymous_place_sends_no_credentials() {
    let rig = rig().await;
    created(&rig, 1, b"bytes").await;
    assert!(
        rig.fake
            .requests()
            .iter()
            .all(|request| request.header("authorization").is_none())
    );
}

#[tokio::test]
async fn a_name_that_holds_another_generation_or_nothing_is_told_apart_by_the_metadata() {
    let rig = rig().await;
    let version = created(&rig, 1, b"first").await;
    let generation = generation_of(&version).expect("digits").to_owned();
    let key = bytes_key(1);
    // The name holds the generation asked about: nothing to tell.
    assert_eq!(
        rig.location
            .what_is_there(&key, Some(&generation))
            .await
            .expect("asked"),
        None
    );
    // The name was written again: another generation.
    rig.location.delete_bytes(&id(1)).await.expect("deleted");
    created(&rig, 1, b"second").await;
    assert_eq!(
        rig.location
            .what_is_there(&key, Some(&generation))
            .await
            .expect("asked"),
        Some(SetAsideOutcome::Changed)
    );
    // The place answers a delete of a generation the name does not hold with 404 (the stand-in
    // does, before any precondition), which says nothing about what the name holds.
    let error = rig
        .location
        .delete(&key, Some(&generation), Some(&generation))
        .await
        .expect_err("not that generation");
    assert_eq!(error.reply(), Reply::NotFound);
    rig.location.delete_bytes(&id(1)).await.expect("deleted");
    assert_eq!(
        rig.location
            .what_is_there(&key, Some(&generation))
            .await
            .expect("asked"),
        Some(SetAsideOutcome::Gone)
    );
}

// ---- a call that stops midway (G3) ----

fn held(rig: &Rig, i: u8, version: &Version) -> (Option<Bytes>, Option<Bytes>) {
    (
        rig.fake.object(&bytes_key(i)),
        rig.fake.object(&aside_key(i, version)),
    )
}

#[tokio::test]
async fn a_set_aside_that_stops_after_the_rewrite_is_finished_by_the_next_call() {
    // The calls: the first and the second request of the rewrite, and the delete.
    for (nth, fault) in [(2, Fault::After), (3, Fault::Before)] {
        let rig = rig().await;
        let version = created(&rig, 1, b"corrupt").await;
        rig.fake.stop_at(nth, fault);
        let error = rig
            .location
            .set_aside(&id(1), &version)
            .await
            .expect_err("the call stopped");
        assert_eq!(error.kind(), LocationErrorKind::Unavailable);
        // The bytes are under the name and under the aside key, never in neither.
        let (name, kept) = held(&rig, 1, &version);
        assert_eq!(name, Some(Bytes::from_static(b"corrupt")), "{fault:?}");
        assert_eq!(kept, Some(Bytes::from_static(b"corrupt")), "{fault:?}");
        // The next call finds the aside key taken and takes the bytes off the name.
        assert_eq!(
            rig.location
                .set_aside(&id(1), &version)
                .await
                .expect("finished"),
            SetAsideOutcome::Moved
        );
        let (name, kept) = held(&rig, 1, &version);
        assert_eq!(name, None);
        assert_eq!(kept, Some(Bytes::from_static(b"corrupt")));
    }
}

#[tokio::test]
async fn a_set_aside_that_stops_before_the_rewrite_is_done_leaves_the_bytes_on_the_name() {
    let rig = rig().await;
    let version = created(&rig, 1, b"corrupt").await;
    rig.fake.stop_at(2, Fault::Before);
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
    rig.fake.stop_at(3, Fault::After);
    rig.location
        .set_aside(&id(1), &version)
        .await
        .expect_err("the answer was lost");
    let (name, kept) = held(&rig, 1, &version);
    assert_eq!(name, None);
    assert_eq!(kept, Some(Bytes::from_static(b"corrupt")));
    assert_eq!(
        rig.location
            .set_aside(&id(1), &version)
            .await
            .expect("answered"),
        SetAsideOutcome::Gone
    );
    assert_eq!(
        rig.location.aside(&id(1), &version).await.expect("read"),
        Some(Bytes::from_static(b"corrupt"))
    );
}

#[tokio::test]
async fn a_create_that_stops_leaves_nothing_or_the_bytes_that_were_passed() {
    let rig = rig().await;
    rig.fake.stop_at(1, Fault::Before);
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

    rig.fake.stop_at(1, Fault::After);
    rig.location
        .create_bytes(&id(2), Bytes::from_static(b"passed"))
        .await
        .expect_err("the answer was lost");
    assert_eq!(
        rig.fake.object(&bytes_key(2)),
        Some(Bytes::from_static(b"passed"))
    );
    // What a later call finds is what was passed, and it is not replaced (C2).
    let generation = rig.fake.generation(&bytes_key(2));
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
    assert_eq!(rig.fake.generation(&bytes_key(2)), generation);
}

#[tokio::test]
async fn a_delete_that_stops_leaves_the_bytes_or_deletes_them() {
    let rig = rig().await;
    created(&rig, 1, b"kept").await;
    rig.fake.stop_at(1, Fault::Before);
    rig.location
        .delete_bytes(&id(1))
        .await
        .expect_err("the call stopped");
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"kept"))
    );
    rig.fake.stop_at(1, Fault::After);
    rig.location
        .delete_bytes(&id(1))
        .await
        .expect_err("the answer was lost");
    assert_eq!(rig.fake.object(&bytes_key(1)), None);
    rig.location.delete_bytes(&id(1)).await.expect("again");
}

#[tokio::test]
async fn an_append_that_stops_stores_the_entry_or_not_and_a_repeat_is_one_item() {
    let rig = rig().await;
    rig.fake.stop_at(1, Fault::Before);
    rig.location
        .append(&entry(1, 1))
        .await
        .expect_err("the call stopped");
    assert!(rig.location.entries(&id(1)).await.expect("read").is_empty());
    rig.fake.stop_at(1, Fault::After);
    rig.location
        .append(&entry(1, 1))
        .await
        .expect_err("the answer was lost");
    assert_eq!(rig.location.entries(&id(1)).await.expect("read").len(), 1);
    rig.location
        .append(&entry(1, 1))
        .await
        .expect("appended again");
    assert_eq!(rig.location.entries(&id(1)).await.expect("read").len(), 1);
}

#[tokio::test]
async fn a_conflict_is_tried_once_more_and_then_reported() {
    let rig = rig().await;
    rig.fake.inject(1, Fault::Conflict);
    assert_eq!(
        rig.location
            .create_bytes(&id(1), Bytes::from_static(b"x"))
            .await
            .expect("created at the second try"),
        Created::Created
    );
    rig.fake.inject(1, Fault::Conflict);
    rig.fake.inject(2, Fault::Conflict);
    let error = rig
        .location
        .create_bytes(&id(2), Bytes::from_static(b"x"))
        .await
        .expect_err("conflicts twice");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert_eq!(rig.fake.object(&bytes_key(2)), None);
}

#[tokio::test]
async fn a_place_that_does_not_answer_ends_the_call_as_unavailable() {
    let rig = rig_with(Timeouts::new(
        Duration::from_millis(300),
        Duration::from_millis(600),
    ))
    .await;
    rig.fake.inject(1, Fault::Stall);
    let started = std::time::Instant::now();
    let error = rig
        .location
        .bytes(&id(1))
        .await
        .expect_err("no answer in time");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_call_is_cut_short_as_a_whole_when_the_time_of_the_operation_runs_out() {
    // A request may wait longer than the call as a whole may: the call ends with the operation.
    let timeouts = Timeouts::new(Duration::from_secs(5), Duration::from_millis(150));
    let rig = rig_with(timeouts).await;
    let version = created(&rig, 1, b"corrupt").await;
    rig.fake.inject(1, Fault::Stall);
    let error = rig
        .location
        .set_aside(&id(1), &version)
        .await
        .expect_err("the call ran out of time");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    // Where it stopped is a state the contract lists.
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"corrupt"))
    );
}

#[tokio::test]
async fn a_delete_answered_412_for_a_generation_that_is_gone_is_told_apart_by_the_metadata() {
    // The documentation does not say whether a generation that the name does not hold is
    // answered 404 or 412; here the place says 412, to the rewrite and to the delete.
    for holds_another in [true, false] {
        let rig = rig().await;
        rig.fake.answer_412_for_a_generation_that_is_gone();
        let version = created(&rig, 1, b"read").await;
        rig.location.delete_bytes(&id(1)).await.expect("deleted");
        if holds_another {
            created(&rig, 1, b"written after").await;
        }
        let before = rig.fake.requests().len();
        let outcome = rig
            .location
            .set_aside(&id(1), &version)
            .await
            .expect("answered");
        let wanted = if holds_another {
            SetAsideOutcome::Changed
        } else {
            SetAsideOutcome::Gone
        };
        assert_eq!(outcome, wanted, "{holds_another}");
        // The delete was reached and answered 412, and the metadata decided.
        let requests = rig.fake.requests();
        let sent = &requests[before..];
        assert!(
            sent.iter().any(|r| r.method == "DELETE"),
            "{holds_another}: the delete was not made"
        );
        assert_eq!(
            sent.last().map(|r| (r.method.as_str(), param(r, "alt"))),
            Some(("GET", None)),
            "{holds_another}: the metadata was asked last"
        );
        // Nothing was taken off, and nothing of what the name holds was touched.
        assert_eq!(rig.fake.object(&aside_key(1, &version)), None);
        assert_eq!(
            rig.fake.object(&bytes_key(1)),
            holds_another.then(|| Bytes::from_static(b"written after"))
        );
    }
}

// ---- a request answered with a server error is made again ----

fn uploads(rig: &Rig) -> usize {
    rig.fake
        .requests()
        .iter()
        .filter(|r| r.method == "POST" && r.key.starts_with("upload/"))
        .count()
}

#[tokio::test]
async fn a_create_succeeds_after_one_server_error() {
    let rig = rig().await;
    rig.fake.inject(1, Fault::Before);
    assert_eq!(
        rig.location
            .create_bytes(&id(1), Bytes::from_static(b"x"))
            .await
            .expect("created at the second request"),
        Created::Created
    );
    assert_eq!(uploads(&rig), 2);
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"x"))
    );
}

#[tokio::test]
async fn a_create_made_again_after_a_lost_answer_says_neither_created_nor_already_there() {
    let rig = rig().await;
    // The first request is applied and answered with an error; the second finds the name
    // taken, by the first or by another call, and cannot tell which.
    rig.fake.inject(1, Fault::After);
    let error = rig
        .location
        .create_bytes(&id(1), Bytes::from_static(b"x"))
        .await
        .expect_err("neither answer is known to be true");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"x"))
    );
    // A create that is not made again still answers that the name was taken.
    assert_eq!(
        rig.location
            .create_bytes(&id(1), Bytes::from_static(b"y"))
            .await
            .expect("answered"),
        Created::AlreadyExists
    );
}

#[tokio::test]
async fn an_append_made_again_after_a_lost_answer_is_the_entry_stored_once() {
    let rig = rig().await;
    rig.fake.inject(1, Fault::After);
    rig.location
        .append(&entry(1, 1))
        .await
        .expect("stored by the first request");
    assert_eq!(rig.location.entries(&id(1)).await.expect("read").len(), 1);
}

#[tokio::test]
async fn a_read_succeeds_after_one_server_error() {
    // The calls of a read: the metadata and the media.
    for nth in [1, 2] {
        let rig = rig().await;
        created(&rig, 1, b"bytes").await;
        rig.fake.inject(nth, Fault::Before);
        let stored = rig
            .location
            .bytes(&id(1))
            .await
            .expect("read")
            .expect("bytes are there");
        assert_eq!(stored.bytes(), &Bytes::from_static(b"bytes"), "{nth}");
    }
}

#[tokio::test]
async fn a_set_aside_succeeds_after_one_server_error_in_any_of_its_requests() {
    // The requests: the two of the rewrite, and the delete.
    for (nth, fault) in [
        (1, Fault::Before),
        (2, Fault::Before),
        (2, Fault::After),
        (3, Fault::Before),
    ] {
        let rig = rig().await;
        let version = created(&rig, 1, b"corrupt").await;
        rig.fake.inject(nth, fault);
        let outcome = rig
            .location
            .set_aside(&id(1), &version)
            .await
            .expect("set aside in spite of the error");
        assert_eq!(outcome, SetAsideOutcome::Moved, "{nth} {fault:?}");
        let (name, kept) = held(&rig, 1, &version);
        assert_eq!(name, None, "{nth} {fault:?}");
        assert_eq!(
            kept,
            Some(Bytes::from_static(b"corrupt")),
            "{nth} {fault:?}"
        );
    }
}

#[tokio::test]
async fn a_set_aside_whose_delete_was_applied_and_answered_with_an_error_says_neither_moved_nor_gone()
 {
    let rig = rig().await;
    let version = created(&rig, 1, b"corrupt").await;
    // The delete is applied and answered with an error; made again, it finds the
    // generation gone, by this call or by another, and cannot tell which.
    rig.fake.inject(3, Fault::After);
    let error = rig
        .location
        .set_aside(&id(1), &version)
        .await
        .expect_err("neither Moved nor Gone is known to be true");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    let (name, kept) = held(&rig, 1, &version);
    assert_eq!(name, None);
    assert_eq!(kept, Some(Bytes::from_static(b"corrupt")));
}

#[tokio::test]
async fn a_create_whose_doubt_came_before_a_conflict_says_neither_created_nor_already_there() {
    let rig = rig().await;
    // The first request is applied and answered with an error, the second meets a
    // conflict, and the try after the conflict finds the name taken.
    rig.fake.inject(1, Fault::After);
    rig.fake.inject(2, Fault::Conflict);
    let error = rig
        .location
        .create_bytes(&id(1), Bytes::from_static(b"x"))
        .await
        .expect_err("neither answer is known to be true");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert_eq!(uploads(&rig), 3);
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"x"))
    );
}

#[tokio::test]
async fn as_many_server_errors_in_a_row_as_there_are_attempts_end_in_unavailable() {
    let attempts = crate::settled::ROUNDS;
    // One fewer in a row passes, and the request is made `attempts` times in all.
    let passing = rig().await;
    created(&passing, 1, b"bytes").await;
    passing.fake.inject_run(1, attempts - 1, Fault::Before);
    let before = passing.fake.requests().len();
    passing
        .location
        .bytes(&id(1))
        .await
        .expect("the last attempt");
    // The metadata took `attempts` requests, and the media one.
    assert_eq!(passing.fake.requests().len() - before, attempts + 1);

    let rig = rig().await;
    created(&rig, 1, b"bytes").await;
    rig.fake.inject_run(1, attempts, Fault::Before);
    let before = rig.fake.requests().len();
    let error = rig
        .location
        .bytes(&id(1))
        .await
        .expect_err("every attempt failed");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    // Exactly `attempts` requests, no more.
    assert_eq!(rig.fake.requests().len() - before, attempts);
}

#[tokio::test]
async fn the_waits_between_attempts_end_with_the_time_of_the_operation() {
    let timeouts = Timeouts::new(Duration::from_secs(5), Duration::from_millis(120));
    let rig = rig_with(timeouts).await;
    rig.fake.stop_at(1, Fault::Before);
    let before = rig.fake.requests().len();
    let error = rig
        .location
        .bytes(&id(1))
        .await
        .expect_err("the operation ran out of time");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    // The two waits are at least 50 ms and 100 ms, more than the 120 ms of the
    // operation together: the last request is never made.
    assert!(rig.fake.requests().len() - before < crate::settled::ROUNDS);
}

#[tokio::test]
async fn a_failure_that_is_not_a_server_error_is_not_made_again() {
    let rig = rig().await;
    let before = rig.fake.requests().len();
    // `409` is not one of them: it is the conflict the writes try once more themselves.
    rig.fake.inject_run(1, 5, Fault::Conflict);
    let error = rig
        .location
        .bytes(&id(1))
        .await
        .expect_err("a conflict is not passed");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
    assert_eq!(rig.fake.requests().len() - before, 1);
}

// ---- the construction conditions ----

#[tokio::test]
async fn a_bucket_that_keeps_versions_is_refused() {
    let fake = FakeGcs::start().await;
    fake.report_bucket(true, 0);
    let refused = GcsLocation::connect(fake.place("space/"), Timeouts::default()).await;
    assert!(matches!(refused, Err(ConnectError::VersionsKept)));
}

#[tokio::test]
async fn a_bucket_that_keeps_what_is_deleted_is_refused() {
    for seconds in [1, 604_800] {
        let fake = FakeGcs::start().await;
        fake.report_bucket(false, seconds);
        let refused = GcsLocation::connect(fake.place("space/"), Timeouts::default()).await;
        assert!(
            matches!(refused, Err(ConnectError::SoftDeleteKept)),
            "{seconds}"
        );
    }
}

#[tokio::test]
async fn a_bucket_without_versions_and_without_soft_delete_is_accepted() {
    let fake = FakeGcs::start().await;
    fake.report_bucket(false, 0);
    assert!(
        GcsLocation::connect(fake.place("space/"), Timeouts::default())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_bucket_that_cannot_be_read_is_reported_with_its_kind() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("address").port();
    drop(listener);
    let place = GcsPlace::new(BUCKET, Prefix::new("").expect("a prefix"))
        .with_endpoint(format!("http://127.0.0.1:{port}"))
        .anonymous();
    match GcsLocation::connect(place, Timeouts::default()).await {
        Err(ConnectError::Place(error)) => {
            assert_eq!(error.kind(), LocationErrorKind::Unavailable);
        }
        other => panic!("expected the place to be unreachable, got {other:?}"),
    }
}

#[tokio::test]
async fn a_status_of_the_place_becomes_the_kind_of_error_the_form_says() {
    // A bucket that is not the one the stand-in serves answers 404 to everything.
    let fake = FakeGcs::start().await;
    let place = GcsPlace::new("another-bucket", Prefix::new("").expect("a prefix"))
        .with_endpoint(fake.endpoint())
        .anonymous();
    match GcsLocation::connect(place, Timeouts::default()).await {
        Err(ConnectError::Place(error)) => assert_eq!(error.kind(), LocationErrorKind::Other),
        other => panic!("expected the bucket to be refused, got {other:?}"),
    }
    let rig = rig().await;
    rig.fake.stop_at(1, Fault::Before);
    let error = rig
        .location
        .bytes(&id(1))
        .await
        .expect_err("the place failed");
    assert_eq!(error.kind(), LocationErrorKind::Unavailable);
}

#[test]
fn a_name_is_encoded_for_a_path_and_a_query() {
    assert_eq!(enc("space/bytes/ab"), "space%2Fbytes%2Fab");
    assert_eq!(enc("a b&c=d"), "a%20b%26c%3Dd");
    assert_eq!(enc("A-z_0.9~"), "A-z_0.9~");
    assert_eq!(enc("é"), "%C3%A9");
}

#[test]
fn a_version_is_a_generation_only_when_it_is_digits() {
    assert_eq!(
        generation_of(&Version::new(Bytes::from_static(b"123"))),
        Some("123")
    );
    for odd in [&b""[..], b"12a", b"\"etag\"", b"\xff"] {
        assert_eq!(
            generation_of(&Version::new(Bytes::copy_from_slice(odd))),
            None
        );
    }
}
