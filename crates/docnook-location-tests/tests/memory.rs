//! Every contract function, run against a fresh `MemoryLocation`.
//!
//! The functions are for adapters to call, and the memory location is the
//! adapter that stands next to them. Each test has the name of the function it
//! runs, so that a verification of the shelf can pin it, and returns what the
//! function returns, so that a broken guarantee fails the test with its name.
//! Memory cannot exercise a race, which the doc of the crate says (KNOWN
//! LIMITATION); the functions that run calls together are run here all the
//! same, and check what the calls return.

use docnook_core::infra::MemoryLocation;
use docnook_location_tests::{self as contract, Checked};

#[tokio::test]
async fn g0_read_after_write() -> Checked {
    contract::g0_read_after_write(&MemoryLocation::new()).await
}

/// Memory has one value per place, so the same one is the writer and the
/// reader.
#[tokio::test]
async fn g0_read_after_write_through() -> Checked {
    let location = MemoryLocation::new();
    contract::g0_read_after_write_through(&location, &location).await
}

#[tokio::test]
async fn c1_created_bytes_can_be_read() -> Checked {
    contract::c1_created_bytes_can_be_read(&MemoryLocation::new()).await
}

#[tokio::test]
async fn c2_earlier_bytes_are_kept() -> Checked {
    contract::c2_earlier_bytes_are_kept(&MemoryLocation::new()).await
}

#[tokio::test]
async fn c3_created_only_when_nothing_was_there() -> Checked {
    contract::c3_created_only_when_nothing_was_there(&MemoryLocation::new()).await
}

#[tokio::test]
async fn c3_concurrent_creates_have_one_winner() -> Checked {
    contract::c3_concurrent_creates_have_one_winner(&MemoryLocation::new()).await
}

#[tokio::test]
async fn c4_the_content_is_not_looked_at() -> Checked {
    contract::c4_the_content_is_not_looked_at(&MemoryLocation::new()).await
}

#[tokio::test]
async fn b1_bytes_and_version_are_of_one_object() -> Checked {
    contract::b1_bytes_and_version_are_of_one_object(&MemoryLocation::new()).await
}

#[tokio::test]
async fn b2_the_same_version_is_the_same_bytes() -> Checked {
    contract::b2_the_same_version_is_the_same_bytes(&MemoryLocation::new()).await
}

#[tokio::test]
async fn size_is_the_length_of_the_bytes() -> Checked {
    contract::size_is_the_length_of_the_bytes(&MemoryLocation::new()).await
}

#[tokio::test]
async fn v1_other_content_has_another_version() -> Checked {
    contract::v1_other_content_has_another_version(&MemoryLocation::new()).await
}

#[tokio::test]
async fn v3_the_version_stays_until_written_again() -> Checked {
    contract::v3_the_version_stays_until_written_again(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s1_other_content_is_not_taken_off() -> Checked {
    contract::s1_other_content_is_not_taken_off(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s1_the_same_content_is_taken_off_or_left() -> Checked {
    contract::s1_the_same_content_is_taken_off_or_left(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s2_what_is_taken_off_is_kept_whole() -> Checked {
    contract::s2_what_is_taken_off_is_kept_whole(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s3_moved_takes_the_bytes_off_the_name() -> Checked {
    contract::s3_moved_takes_the_bytes_off_the_name(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s4_changed_and_gone_say_what_the_name_holds() -> Checked {
    contract::s4_changed_and_gone_say_what_the_name_holds(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s5_one_of_concurrent_set_asides_moves() -> Checked {
    contract::s5_one_of_concurrent_set_asides_moves(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s6_the_name_does_not_hold_the_bytes_after_a_set_aside() -> Checked {
    contract::s6_the_name_does_not_hold_the_bytes_after_a_set_aside(&MemoryLocation::new()).await
}

#[tokio::test]
async fn s6_concurrent_set_asides_all_leave_the_name_clear() -> Checked {
    contract::s6_concurrent_set_asides_all_leave_the_name_clear(&MemoryLocation::new()).await
}

#[tokio::test]
async fn x1_aside_reads_what_was_put() -> Checked {
    contract::x1_aside_reads_what_was_put(&MemoryLocation::new()).await
}

#[tokio::test]
async fn x2_reading_aside_changes_nothing() -> Checked {
    contract::x2_reading_aside_changes_nothing(&MemoryLocation::new()).await
}

#[tokio::test]
async fn d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside() -> Checked {
    contract::d1_delete_leaves_no_bytes_and_keeps_what_was_set_aside(&MemoryLocation::new()).await
}

#[tokio::test]
async fn d2_deleting_nothing_succeeds() -> Checked {
    contract::d2_deleting_nothing_succeeds(&MemoryLocation::new()).await
}

#[tokio::test]
async fn a1_an_appended_entry_is_read() -> Checked {
    contract::a1_an_appended_entry_is_read(&MemoryLocation::new()).await
}

#[tokio::test]
async fn a2_appending_keeps_what_is_stored() -> Checked {
    contract::a2_appending_keeps_what_is_stored(&MemoryLocation::new()).await
}

#[tokio::test]
async fn a2_concurrent_appends_all_stay() -> Checked {
    contract::a2_concurrent_appends_all_stay(&MemoryLocation::new()).await
}
