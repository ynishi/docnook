//! The contract of the port, run against an emulator of the JSON API of Google
//! Cloud Storage, when one is named by the environment variable
//! `DOCNOOK_TEST_GCS_ENDPOINT` (its endpoint, such as `http://localhost:4443`).
//! Without the variable each test prints a line saying it skipped and passes.
//!
//! `just test-gcs` runs them, and the CI workflow starts the emulator it names
//! and runs that recipe. Each test uses a prefix of its own in the bucket, so the
//! location a function is given is empty and nothing else writes under it.
//!
//! Each test has the name of the function of `docnook-location-tests` that it
//! runs, as in `tests`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

// `GcsLocation` is `AsideRead` through the impl in `tests`.
use docnook_location_tests::{self as contract, Checked};

use super::*;

/// The variable that names the emulator.
const ENDPOINT: &str = "DOCNOOK_TEST_GCS_ENDPOINT";

/// The bucket the tests use; they make it when it is not there.
const BUCKET: &str = "docnook-test";

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Rig {
    location: GcsLocation,
    /// Another value that points at the same place, as another process would.
    second: GcsLocation,
}

/// A prefix that no other test, and no other run, has used.
fn prefix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    format!(
        "t{}-{nanos}-{}/",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The rig, or `None` after printing that the test is skipped.
async fn rig() -> Option<Rig> {
    let Ok(endpoint) = std::env::var(ENDPOINT) else {
        println!("skip: {ENDPOINT} is not set, so this test does not run against an emulator");
        return None;
    };
    // The bucket may be there already; whether it is not usable shows at `connect`.
    let _ = reqwest::Client::new()
        .post(format!(
            "{}/storage/v1/b?project=docnook-test",
            endpoint.trim_end_matches('/')
        ))
        .header("content-type", "application/json")
        .body(format!("{{\"name\":\"{BUCKET}\"}}"))
        .send()
        .await;
    let prefix = prefix();
    let place = || {
        GcsPlace::new(BUCKET, Prefix::new(&prefix).expect("a prefix"))
            .with_endpoint(endpoint.clone())
            .anonymous()
    };
    let location = GcsLocation::connect(place(), Timeouts::default())
        .await
        .expect("a bucket of the emulator");
    let second = GcsLocation::connect(place(), Timeouts::default())
        .await
        .expect("a bucket of the emulator");
    Some(Rig { location, second })
}

#[tokio::test]
async fn g0_read_after_write() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::g0_read_after_write(&rig.location).await
}

#[tokio::test]
async fn g0_read_after_write_through() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::g0_read_after_write_through(&rig.location, &rig.second).await
}

#[tokio::test]
async fn c1_created_bytes_can_be_read() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::c1_created_bytes_can_be_read(&rig.location).await
}

#[tokio::test]
async fn c2_earlier_bytes_are_kept() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::c2_earlier_bytes_are_kept(&rig.location).await
}

#[tokio::test]
async fn c3_created_only_when_nothing_was_there() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::c3_created_only_when_nothing_was_there(&rig.location).await
}

#[tokio::test]
async fn c3_concurrent_creates_have_one_winner() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::c3_concurrent_creates_have_one_winner(&rig.location).await
}

#[tokio::test]
async fn c4_the_content_is_not_looked_at() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::c4_the_content_is_not_looked_at(&rig.location).await
}

#[tokio::test]
async fn b1_bytes_and_version_are_of_one_object() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::b1_bytes_and_version_are_of_one_object(&rig.location).await
}

#[tokio::test]
async fn b2_the_same_version_is_the_same_bytes() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::b2_the_same_version_is_the_same_bytes(&rig.location).await
}

#[tokio::test]
async fn size_is_the_length_of_the_bytes() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::size_is_the_length_of_the_bytes(&rig.location).await
}

#[tokio::test]
async fn v1_other_content_has_another_version() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::v1_other_content_has_another_version(&rig.location).await
}

#[tokio::test]
async fn v3_the_version_stays_until_written_again() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::v3_the_version_stays_until_written_again(&rig.location).await
}

#[tokio::test]
async fn s1_other_content_is_not_taken_off() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s1_other_content_is_not_taken_off(&rig.location).await
}

#[tokio::test]
async fn s1_the_same_content_is_taken_off_or_left() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s1_the_same_content_is_taken_off_or_left(&rig.location).await
}

#[tokio::test]
async fn s2_what_is_taken_off_is_kept_whole() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s2_what_is_taken_off_is_kept_whole(&rig.location).await
}

#[tokio::test]
async fn s3_moved_takes_the_bytes_off_the_name() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s3_moved_takes_the_bytes_off_the_name(&rig.location).await
}

#[tokio::test]
async fn s4_changed_and_gone_say_what_the_name_holds() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s4_changed_and_gone_say_what_the_name_holds(&rig.location).await
}

#[tokio::test]
async fn s5_one_of_concurrent_set_asides_moves() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s5_one_of_concurrent_set_asides_moves(&rig.location).await
}

#[tokio::test]
async fn s6_the_name_does_not_hold_the_bytes_after_a_set_aside() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s6_the_name_does_not_hold_the_bytes_after_a_set_aside(&rig.location).await
}

#[tokio::test]
async fn s6_concurrent_set_asides_all_leave_the_name_clear() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::s6_concurrent_set_asides_all_leave_the_name_clear(&rig.location).await
}

#[tokio::test]
async fn x1_aside_reads_what_was_put() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::x1_aside_reads_what_was_put(&rig.location).await
}

#[tokio::test]
async fn x2_reading_aside_changes_nothing() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::x2_reading_aside_changes_nothing(&rig.location).await
}

#[tokio::test]
async fn d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside(&rig.location).await
}

#[tokio::test]
async fn d2_deleting_nothing_succeeds() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::d2_deleting_nothing_succeeds(&rig.location).await
}

#[tokio::test]
async fn a1_an_appended_entry_is_read() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::a1_an_appended_entry_is_read(&rig.location).await
}

#[tokio::test]
async fn a2_appending_keeps_what_is_stored() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::a2_appending_keeps_what_is_stored(&rig.location).await
}

#[tokio::test]
async fn a2_concurrent_appends_all_stay() -> Checked {
    let Some(rig) = rig().await else {
        return Ok(());
    };
    contract::a2_concurrent_appends_all_stay(&rig.location).await
}
