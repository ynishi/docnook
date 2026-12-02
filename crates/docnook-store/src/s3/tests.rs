//! The tests of [`AwsS3Location`]: the contract of the port, run against the
//! stand-in of S3; what the adapter leaves when a call stops midway; the
//! conditions it sends; and what it does when the place is not as it needs.
//!
//! Each test of the contract has the name of the function of
//! `docnook-location-tests` that it runs, so that a verification of the shelf
//! can pin it.

use std::time::Duration;

use aws_sdk_s3::Client;
use aws_sdk_s3::config::http::HttpResponse;
use aws_smithy_mocks::{Rule, RuleMode, mock, mock_client};
use aws_smithy_runtime_api::http::StatusCode;
use aws_smithy_types::body::SdkBody;
use bytes::Bytes;
use docnook_core::app::{
    Created, Location, LocationError, LocationErrorKind, SetAsideOutcome, Version,
};
use docnook_core::domain::{
    Actor, Addition, ByteSize, Decoded, DocumentId, Entry, EntryKind, MediaType, Timestamp,
};
use docnook_location_tests::{self as contract, AsideRead, Checked};

use super::*;
use crate::fake_s3::{BUCKET, FakeS3, Fault, Flavor};
use crate::form::Prefix;

impl AsideRead for AwsS3Location {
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
    location: AwsS3Location,
    /// Another value that points at the same place, as another process would.
    second: AwsS3Location,
}

async fn rig_with(timeouts: Timeouts) -> Rig {
    let fake = FakeS3::start(Flavor::Aws).await;
    let location = AwsS3Location::connect(fake.place("space/"), timeouts)
        .await
        .expect("a bucket without versions");
    let second = AwsS3Location::connect(fake.place("space/"), timeouts)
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
    let keys = rig.fake.keys();
    assert_eq!(keys.len(), 2);
    assert!(keys.contains(&bytes_key(1)));
    assert!(
        keys.iter()
            .any(|key| key.starts_with(&format!("space/entries/{}/", hex::encode([1u8; 32]))))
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
    // Nothing of another document, and nothing that is not an item, is listed.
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
    assert!(rig.fake.keys().is_empty());
}

// ---- the conditions the adapter sends ----

#[tokio::test]
async fn the_requests_carry_the_conditions_the_guarantees_rest_on() {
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
    let puts: Vec<_> = sent.iter().filter(|r| r.method == "PUT").collect();
    // create_bytes, append, and the copy of the set-aside: each is conditional.
    assert_eq!(puts.len(), 3);
    for put in &puts {
        assert_eq!(put.header("if-none-match"), Some("*"), "{}", put.key);
    }
    let copy = puts
        .iter()
        .find(|r| r.header("x-amz-copy-source").is_some())
        .expect("a copy");
    assert_eq!(
        copy.header("x-amz-copy-source"),
        Some(format!("{BUCKET}/{}", bytes_key(1)).as_str())
    );
    assert_eq!(
        copy.header("x-amz-copy-source-if-match").map(str::as_bytes),
        Some(version.as_bytes())
    );
    let delete = sent
        .iter()
        .find(|r| r.method == "DELETE")
        .expect("a delete");
    assert_eq!(delete.key, bytes_key(1));
    assert_eq!(
        delete.header("if-match").map(str::as_bytes),
        Some(version.as_bytes())
    );
    assert_eq!(delete.param("versionId"), None);
}

// ---- a call that stops midway (G3) ----

/// What the stand-in holds under the name and under the aside key.
fn held(rig: &Rig, i: u8, version: &Version) -> (Option<Bytes>, Option<Bytes>) {
    (
        rig.fake.object(&bytes_key(i)),
        rig.fake.object(&aside_key(i, version)),
    )
}

#[tokio::test]
async fn a_set_aside_that_stops_after_the_copy_is_finished_by_the_next_call() {
    for (nth, fault) in [(1, Fault::After), (2, Fault::Before)] {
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
        let (name, kept) = held(&rig, 1, &version);
        assert_eq!(name, Some(Bytes::from_static(b"corrupt")), "{fault:?}");
        assert_eq!(kept, Some(Bytes::from_static(b"corrupt")), "{fault:?}");
        // The next call goes on to the delete and takes them off.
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
async fn a_set_aside_that_stops_after_the_delete_leaves_the_bytes_kept() {
    let rig = rig().await;
    let version = created(&rig, 1, b"corrupt").await;
    rig.fake.inject(2, Fault::After);
    rig.location
        .set_aside(&id(1), &version)
        .await
        .expect_err("the answer was lost");
    let (name, kept) = held(&rig, 1, &version);
    assert_eq!(name, None);
    assert_eq!(kept, Some(Bytes::from_static(b"corrupt")));
    // The next call finds the name clear, which is S4's `Gone`; nothing is lost.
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
    rig.fake.inject(1, Fault::Before);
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

    rig.fake.inject(1, Fault::After);
    rig.location
        .create_bytes(&id(2), Bytes::from_static(b"passed"))
        .await
        .expect_err("the answer was lost");
    assert_eq!(
        rig.fake.object(&bytes_key(2)),
        Some(Bytes::from_static(b"passed"))
    );
    // What a later call finds is what was passed, and it is not replaced (C2).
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
}

#[tokio::test]
async fn a_delete_that_stops_leaves_the_bytes_or_deletes_them() {
    let rig = rig().await;
    created(&rig, 1, b"kept").await;
    rig.fake.inject(1, Fault::Before);
    rig.location
        .delete_bytes(&id(1))
        .await
        .expect_err("the call stopped");
    assert_eq!(
        rig.fake.object(&bytes_key(1)),
        Some(Bytes::from_static(b"kept"))
    );
    rig.fake.inject(1, Fault::After);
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

// ---- the construction condition ----

#[tokio::test]
async fn a_bucket_that_keeps_versions_is_refused() {
    for status in ["Enabled", "Suspended"] {
        let fake = FakeS3::start(Flavor::Aws).await;
        fake.report_versioning(Some(status));
        let refused = AwsS3Location::connect(fake.place("space/"), Timeouts::default()).await;
        assert!(
            matches!(refused, Err(ConnectError::VersionsKept)),
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_bucket_that_never_had_versioning_is_accepted() {
    let fake = FakeS3::start(Flavor::Aws).await;
    fake.report_versioning(None);
    assert!(
        AwsS3Location::connect(fake.place("space/"), Timeouts::default())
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
    match AwsS3Location::connect(place, Timeouts::default()).await {
        Err(ConnectError::Place(error)) => {
            assert_eq!(error.kind(), LocationErrorKind::Unavailable);
        }
        other => panic!("expected the place to be unreachable, got {other:?}"),
    }
}

// ---- how the client is built ----

#[tokio::test]
async fn the_client_has_timeouts_no_retries_and_a_checksum_rule_for_a_custom_endpoint() {
    let rig = rig_with(Timeouts::new(
        Duration::from_secs(7),
        Duration::from_secs(11),
    ))
    .await;
    let config = rig.location.store.client().config();
    let timeouts = config.timeout_config().expect("timeouts are set");
    assert_eq!(
        timeouts.operation_attempt_timeout(),
        Some(Duration::from_secs(7))
    );
    assert_eq!(timeouts.operation_timeout(), Some(Duration::from_secs(11)));
    assert_eq!(
        config
            .retry_config()
            .expect("a retry config")
            .max_attempts(),
        1
    );
    // A place with an endpoint of its own gets the checksum only where it is required.
    assert_eq!(
        config.request_checksum_calculation(),
        Some(&aws_sdk_s3::config::RequestChecksumCalculation::WhenRequired)
    );

    // The provider's own endpoint keeps the default of the SDK; the timeouts and
    // the retries are the same.
    let own = Place::new("us-east-1", BUCKET, Prefix::new("").expect("a prefix"))
        .with_credentials("test-key", "test-secret");
    let client = wire::client(&own, Timeouts::default()).await;
    let config = client.config();
    assert_eq!(
        config.request_checksum_calculation(),
        Some(&aws_sdk_s3::config::RequestChecksumCalculation::WhenSupported)
    );
    assert_eq!(
        config
            .retry_config()
            .expect("a retry config")
            .max_attempts(),
        1
    );
    assert_eq!(
        config
            .timeout_config()
            .expect("timeouts are set")
            .operation_timeout(),
        Some(Timeouts::default().operation())
    );
}

// ---- the requests the SDK is asked to make (aws-smithy-mocks) ----

fn http(status: u16) -> impl Fn() -> HttpResponse + Send + Sync + 'static {
    move || {
        HttpResponse::new(
            StatusCode::try_from(status).expect("a status"),
            SdkBody::empty(),
        )
    }
}

fn mocked(rules: &[&Rule]) -> AwsS3Location {
    let client: Client = mock_client!(aws_sdk_s3, RuleMode::MatchAny, rules, |config| config
        .force_path_style(true));
    let place = Place::new(
        "us-east-1",
        "mock-bucket",
        Prefix::new("p/").expect("a prefix"),
    );
    AwsS3Location::assume(Store::new(client, &place, Timeouts::default()))
}

fn bytes_name(i: u8) -> String {
    format!("p/bytes/{}", hex::encode([i; 32]))
}

#[tokio::test]
async fn create_bytes_asks_the_place_to_store_only_where_nothing_is() {
    let wanted = bytes_name(1);
    let exists = mock!(Client::put_object)
        .match_requests(move |put| {
            put.key() == Some(wanted.as_str()) && put.if_none_match() == Some("*")
        })
        .then_http_response(http(412));
    let wanted = bytes_name(2);
    let stores = mock!(Client::put_object)
        .match_requests(move |put| {
            put.key() == Some(wanted.as_str()) && put.if_none_match() == Some("*")
        })
        .then_output(|| {
            aws_sdk_s3::operation::put_object::PutObjectOutput::builder()
                .e_tag("\"x\"")
                .build()
        });
    let location = mocked(&[&exists, &stores]);
    assert_eq!(
        location
            .create_bytes(&id(1), Bytes::from_static(b"a"))
            .await
            .expect("answered"),
        Created::AlreadyExists
    );
    assert_eq!(
        location
            .create_bytes(&id(2), Bytes::from_static(b"a"))
            .await
            .expect("answered"),
        Created::Created
    );
    assert_eq!(exists.num_calls(), 1);
    assert_eq!(stores.num_calls(), 1);
}

#[tokio::test]
async fn append_asks_the_place_to_store_only_where_nothing_is_and_takes_a_repeat_as_done() {
    let repeat = mock!(Client::put_object)
        .match_requests(|put| {
            put.if_none_match() == Some("*")
                && put.key().is_some_and(|key| key.starts_with("p/entries/"))
        })
        .then_http_response(http(412));
    let location = mocked(&[&repeat]);
    location.append(&entry(1, 1)).await.expect("done");
    assert_eq!(repeat.num_calls(), 1);
}

#[tokio::test]
async fn set_aside_copies_from_the_tag_read_and_deletes_with_the_same_tag() {
    let version = Version::new(Bytes::from_static(b"\"tag\""));
    let aside = format!(
        "p/aside/{}/{}",
        hex::encode([1u8; 32]),
        hex::encode(b"\"tag\"")
    );
    let source = format!("mock-bucket/{}", bytes_name(1));
    let copy = mock!(Client::copy_object)
        .match_requests(move |copy| {
            copy.copy_source() == Some(source.as_str())
                && copy.key() == Some(aside.as_str())
                && copy.copy_source_if_match() == Some("\"tag\"")
                && copy.if_none_match() == Some("*")
        })
        .then_output(|| aws_sdk_s3::operation::copy_object::CopyObjectOutput::builder().build());
    let wanted = bytes_name(1);
    let delete = mock!(Client::delete_object)
        .match_requests(move |delete| {
            delete.key() == Some(wanted.as_str())
                && delete.if_match() == Some("\"tag\"")
                && delete.version_id().is_none()
        })
        .then_http_response(http(204));
    let location = mocked(&[&copy, &delete]);
    assert_eq!(
        location
            .set_aside(&id(1), &version)
            .await
            .expect("answered"),
        SetAsideOutcome::Moved
    );
    assert_eq!((copy.num_calls(), delete.num_calls()), (1, 1));
}

/// A set-aside of which the copy answers `copy` and the delete answers
/// `delete`, with the answers of a `HeadObject` after a copy that found no
/// source.
async fn set_aside_answered(copy: u16, delete: Option<u16>, head: Option<u16>) -> SetAsideOutcome {
    let version = Version::new(Bytes::from_static(b"\"tag\""));
    let copy_rule = mock!(Client::copy_object).then_http_response(http(copy));
    let delete_rule = mock!(Client::delete_object).then_http_response(http(delete.unwrap_or(500)));
    let head_rule = mock!(Client::head_object).then_http_response(http(head.unwrap_or(500)));
    mocked(&[&copy_rule, &delete_rule, &head_rule])
        .set_aside(&id(1), &version)
        .await
        .expect("answered")
}

#[tokio::test]
async fn set_aside_reads_the_answers_of_the_place_by_what_they_mean() {
    // The copy found the name changed, or the aside key taken: the delete decides.
    assert_eq!(
        set_aside_answered(412, Some(204), None).await,
        SetAsideOutcome::Moved
    );
    assert_eq!(
        set_aside_answered(412, Some(412), None).await,
        SetAsideOutcome::Changed
    );
    assert_eq!(
        set_aside_answered(200, Some(404), None).await,
        SetAsideOutcome::Gone
    );
    // The copy found no source: the name is asked.
    assert_eq!(
        set_aside_answered(404, None, Some(404)).await,
        SetAsideOutcome::Gone
    );
}

#[tokio::test]
async fn delete_bytes_is_not_conditional_and_nothing_to_delete_is_success() {
    let wanted = bytes_name(1);
    let rule = mock!(Client::delete_object)
        .match_requests(move |delete| {
            delete.key() == Some(wanted.as_str())
                && delete.if_match().is_none()
                && delete.version_id().is_none()
        })
        .then_http_response(http(404));
    mocked(&[&rule])
        .delete_bytes(&id(1))
        .await
        .expect("success");
    assert_eq!(rule.num_calls(), 1);
}

#[tokio::test]
async fn a_status_of_the_place_becomes_the_kind_of_error_the_form_says() {
    for (status, kind) in [
        (401, LocationErrorKind::Denied),
        (403, LocationErrorKind::Denied),
        (429, LocationErrorKind::Unavailable),
        (503, LocationErrorKind::Unavailable),
        (400, LocationErrorKind::Other),
    ] {
        let rule = mock!(Client::put_object).then_http_response(http(status));
        let error = mocked(&[&rule])
            .create_bytes(&id(1), Bytes::from_static(b"x"))
            .await
            .expect_err("failed");
        assert_eq!(error.kind(), kind, "{status}");
    }
}
