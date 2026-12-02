//! The memory budget: what a permit counts, when it comes back, and how the
//! reservation of an add is used.

mod support;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use docnook_server::budget::{Budget, BudgetRefused};
use support::{ALICE, Options, add, get_request, id_of, plain, send, send_unread};

const KIB: u64 = 1024;

fn budget(kib: u64) -> Arc<Budget> {
    Arc::new(Budget::new(kib * KIB, Duration::from_millis(50)))
}

#[tokio::test]
async fn a_get_holds_its_memory_until_the_body_of_the_response_is_gone() {
    // Twice a document is the most an add of it can take, so a budget of exactly that
    // holds two reads of the document and not three.
    let bytes = vec![5_u8; 5 * 1024];
    let options = Options {
        budget_bytes: 10 * KIB,
        budget_wait: Duration::from_millis(50),
        ..Options::default()
    };
    let (router, budget) = plain(options);
    add(&router, ALICE, &bytes).await;
    assert_eq!(budget.available(), 10 * KIB);

    let path = format!("/v1/documents/{}", id_of(&bytes));
    let (first_status, first) = send_unread(&router, get_request(ALICE, &path)).await;
    let (second_status, second) = send_unread(&router, get_request(ALICE, &path)).await;
    assert_eq!(first_status, StatusCode::OK);
    assert_eq!(second_status, StatusCode::OK);
    // The handlers are done and the bodies have not been read: the memory is still
    // counted.
    assert_eq!(budget.available(), 0);

    let refused = send(&router, get_request(ALICE, &path)).await;
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.code(), "unavailable");

    // The first body is gone, and what it counted is back for the next get.
    drop(first);
    assert_eq!(budget.available(), 5 * KIB);
    let next = send(&router, get_request(ALICE, &path)).await;
    assert_eq!(next.status, StatusCode::OK);
    drop(next);
    drop(second);
    assert_eq!(budget.available(), 10 * KIB);
}

#[tokio::test]
async fn bytes_are_counted_in_whole_units_and_come_back_when_the_permit_is_dropped() {
    let budget = budget(8);
    let permit = budget.take(1).await.expect("a byte");
    assert_eq!(permit.counted(), KIB);
    assert_eq!(budget.available(), 7 * KIB);
    let more = budget.take(2 * KIB + 1).await.expect("three units");
    assert_eq!(budget.available(), 4 * KIB);
    drop(permit);
    drop(more);
    assert_eq!(budget.available(), 8 * KIB);
    let nothing = budget.take(0).await.expect("no bytes");
    assert_eq!(nothing.counted(), 0);
    assert_eq!(budget.available(), 8 * KIB);
}

#[tokio::test]
async fn the_budget_refuses_by_saying_busy_or_too_large() {
    let budget = budget(8);
    assert_eq!(
        budget.take(9 * KIB).await.expect_err("more than there is"),
        BudgetRefused::TooLarge
    );
    let all = budget.take(8 * KIB).await.expect("all of it");
    assert_eq!(
        budget.take(KIB).await.expect_err("in use"),
        BudgetRefused::Busy
    );
    drop(all);
    assert!(budget.take(KIB).await.is_ok());

    // An add takes twice its size.
    assert_eq!(
        budget.reserve(5 * KIB).await.err(),
        Some(BudgetRefused::TooLarge)
    );
    let (body, reservation) = budget.reserve(4 * KIB).await.expect("twice 4 KiB");
    assert_eq!(budget.available(), 0);
    assert_eq!(reservation.left(), 4 * KIB);
    assert_eq!(
        budget.take(KIB).await.expect_err("in use"),
        BudgetRefused::Busy
    );
    drop(body);
    drop(reservation);
    assert_eq!(budget.available(), 8 * KIB);
}

#[tokio::test]
async fn the_reservation_is_used_before_the_whole_and_goes_back_to_the_reservation() {
    let budget = budget(64);
    let (body, reservation) = budget.reserve(4 * KIB).await.expect("twice 4 KiB");
    assert_eq!(budget.available(), 56 * KIB);
    assert_eq!(reservation.left(), 4 * KIB);

    let whole = Arc::clone(&budget);
    let seen = reservation
        .clone()
        .scope(async move {
            // A read of the size of the reservation takes none of the whole.
            let first = whole.take(4 * KIB).await.expect("from the reservation");
            let during = (whole.available(), first.counted());
            drop(first);
            // It is back in the reservation, and the next read of the same add uses
            // it again.
            let second = whole
                .take(4 * KIB)
                .await
                .expect("from the reservation again");
            let again = (whole.available(), second.counted());
            drop(second);
            (during, again)
        })
        .await;
    assert_eq!(seen, ((56 * KIB, 4 * KIB), (56 * KIB, 4 * KIB)));
    assert_eq!(reservation.left(), 4 * KIB);
    assert_eq!(budget.available(), 56 * KIB);

    drop(body);
    drop(reservation);
    assert_eq!(budget.available(), 64 * KIB);
}

#[tokio::test]
async fn bytes_longer_than_the_reservation_take_the_rest_from_the_whole() {
    let budget = budget(64);
    let (body, reservation) = budget.reserve(4 * KIB).await.expect("twice 4 KiB");
    let whole = Arc::clone(&budget);
    reservation
        .clone()
        .scope(async move {
            let long = whole
                .take(10 * KIB)
                .await
                .expect("4 from the reservation, 6 more");
            assert_eq!(long.counted(), 10 * KIB);
            assert_eq!(whole.available(), 56 * KIB - 6 * KIB);
            drop(long);
            assert_eq!(whole.available(), 56 * KIB);
        })
        .await;
    assert_eq!(reservation.left(), 4 * KIB);
    drop(body);
    drop(reservation);
    assert_eq!(budget.available(), 64 * KIB);
}

#[tokio::test]
async fn what_the_reservation_lacks_is_refused_when_the_whole_cannot_give_it() {
    let budget = budget(16);
    let (body, reservation) = budget.reserve(2 * KIB).await.expect("twice 2 KiB");
    let whole = Arc::clone(&budget);
    let hold = budget.take(12 * KIB).await.expect("the rest");
    let refused = reservation
        .clone()
        .scope(async move {
            whole
                .take(3 * KIB)
                .await
                .expect_err("2 are there, 1 is not")
        })
        .await;
    assert_eq!(refused, BudgetRefused::Busy);
    // What was taken from the reservation on the way is back in it.
    assert_eq!(reservation.left(), 2 * KIB);
    drop((body, hold, reservation));
    assert_eq!(budget.available(), 16 * KIB);
}

#[tokio::test]
async fn a_spawned_task_does_not_inherit_the_reservation() {
    let budget = budget(64);
    let (body, reservation) = budget.reserve(4 * KIB).await.expect("twice 4 KiB");
    let whole = Arc::clone(&budget);
    reservation
        .clone()
        .scope(async move {
            let inside = Arc::clone(&whole);
            let (available, left_unused) = tokio::spawn(async move {
                // Not inside the scope of the reservation: this is taken from the whole.
                let permit = inside.take(KIB).await.expect("from the whole");
                let seen = inside.available();
                drop(permit);
                (seen, inside.available())
            })
            .await
            .expect("the task");
            assert_eq!(available, 55 * KIB);
            assert_eq!(left_unused, 56 * KIB);
            // The task that is in the scope still has the reservation whole.
            let own = whole.take(4 * KIB).await.expect("from the reservation");
            assert_eq!(whole.available(), 56 * KIB);
            drop(own);
        })
        .await;
    drop(body);
    drop(reservation);
    assert_eq!(budget.available(), 64 * KIB);
}
