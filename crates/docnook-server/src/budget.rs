//! The memory the server may hold for bytes: [`Budget`], and the reservation of one
//! request.
//!
//! Every use case holds the bytes of a document whole (`Upload` and `Stored` are
//! `Bytes`), so the server has to count what it holds, and it does not believe a
//! client's size for that ("Nothing here is believed", see
//! [`Upload`](docnook_core::app::Upload)). One [`Budget`] is shared by the whole
//! process. It is a semaphore counted in units of 1 KiB, so that a budget of more
//! than 4 GiB fits the counter, and a number of bytes is rounded up to whole units:
//! what is counted is never less than what is held.
//!
//! ```text
//! add       http:    Budget::reserve(size)  takes 2 x size, waits at most `wait`
//!                      |- Permit        size   the body, held by the handler
//!                      `- Reservation   size   the task's: what a read-back may use
//!                    Reservation::scope(..)  runs the use case with the reservation
//!                    places::Budgeted        Budget::take(len)  --> from the reservation,
//!                                                                   not from the whole
//!
//! get       places::Budgeted:  Location::size, Budget::take(len) from the whole,
//! verify                       Location::bytes; the permit goes with the bytes
//! remove
//! ```
//!
//! # The reservation
//!
//! An add holds the body and then reads the stored bytes back, twice at most and one
//! after the other: that is 2 x `size` and not more, and counting the read-back
//! again from the whole budget would count the same memory twice and, held while
//! waiting for the whole, could never be given back. So the add takes both at the
//! start, keeps one half as the body's [`Permit`] and gives the other to the task as
//! a [`Reservation`]. [`Budget::take`] takes from the reservation of the task when
//! there is one, and only for what the reservation lacks (bytes that are longer
//! than the size claimed, which means corrupt bytes) from the whole, waiting at most
//! `wait` for it. A [`Permit`] taken from the reservation goes back to it when it is
//! dropped, so the next read of the same add uses the same memory.
//!
//! The reservation is found by the task-local [`Reservation::scope`] sets, so it
//! reaches the code a future awaits and no further: a task that is `spawn`ed does
//! not inherit it and takes from the whole. That is the intended limit (the use
//! cases await their locations and spawn nothing that holds bytes, except the
//! digest, which holds a clone of bytes that are already counted); the test
//! `a_spawned_task_does_not_inherit_the_reservation` pins it.
//!
//! # Errors
//!
//! [`BudgetRefused::Busy`]: the memory is in use and did not come free within the
//! wait; trying again later may succeed. [`BudgetRefused::TooLarge`]: the bytes are
//! longer than the whole budget; trying again never helps. What each means to a
//! client is decided by [`crate::status`] (for an add) and by
//! [`crate::places::Budgeted`] (for what is read), and by nothing else.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// The size of one unit the budget counts in.
const UNIT: u64 = 1024;

/// The most units a semaphore can be asked for at once.
const MOST_UNITS: u64 = u32::MAX as u64;

/// How many units hold `bytes`, rounded up.
fn units(bytes: u64) -> u64 {
    bytes.div_ceil(UNIT)
}

/// Why the memory was not given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum BudgetRefused {
    /// The memory is in use and did not come free within the wait.
    #[error("the memory the server may hold is in use")]
    Busy,
    /// The bytes are longer than the whole budget.
    #[error("the bytes are longer than the memory the server may hold")]
    TooLarge,
}

/// The memory the process may hold for bytes.
#[derive(Debug)]
pub struct Budget {
    semaphore: Arc<Semaphore>,
    total: u64,
    wait: Duration,
}

impl Budget {
    /// A budget of `bytes` (rounded down to whole units of 1 KiB), where a request
    /// for memory waits at most `wait` for it to come free.
    #[must_use]
    pub fn new(bytes: u64, wait: Duration) -> Self {
        let total = (bytes / UNIT).min(MOST_UNITS);
        let permits = usize::try_from(total).unwrap_or(Semaphore::MAX_PERMITS);
        Self {
            semaphore: Arc::new(Semaphore::new(permits.min(Semaphore::MAX_PERMITS))),
            total,
            wait,
        }
    }

    /// How many bytes are free now, in whole units of 1 KiB. A moment's reading: it
    /// is for a test and for a log, not for a decision.
    #[must_use]
    pub fn available(&self) -> u64 {
        u64::try_from(self.semaphore.available_permits())
            .unwrap_or(u64::MAX)
            .saturating_mul(UNIT)
    }

    /// Takes the memory for `bytes` that are about to be held.
    ///
    /// Inside [`Reservation::scope`] the reservation of the task is used first, and
    /// only what it lacks is taken from the whole, waiting at most the wait of the
    /// budget; outside, all of it is taken from the whole. The permit is returned
    /// when it is dropped.
    ///
    /// # Errors
    ///
    /// [`BudgetRefused::TooLarge`] when what the reservation lacks is longer than
    /// the whole budget, [`BudgetRefused::Busy`] when it did not come free in time.
    pub async fn take(&self, bytes: u64) -> Result<Permit, BudgetRefused> {
        let wanted = units(bytes);
        if wanted == 0 {
            return Ok(Permit::empty());
        }
        let (reserved, lacking) = match RESERVATION.try_with(|held| held.take_up_to(wanted)) {
            Ok(taken) => taken,
            Err(_) => (None, wanted),
        };
        let whole = self.acquire(lacking).await?;
        Ok(Permit { whole, reserved })
    }

    /// Takes the memory an add needs at the start: twice `size`, for the body and
    /// for what is read back. The body's half is the [`Permit`]; the other half is
    /// the [`Reservation`] the add runs its use case under.
    ///
    /// # Errors
    ///
    /// [`BudgetRefused::TooLarge`] when twice `size` is longer than the whole budget,
    /// [`BudgetRefused::Busy`] when it did not come free in time.
    pub async fn reserve(&self, size: u64) -> Result<(Permit, Reservation), BudgetRefused> {
        let half = units(size);
        let both = half.checked_mul(2).ok_or(BudgetRefused::TooLarge)?;
        let Some(mut whole) = self.acquire(both).await? else {
            return Ok((Permit::empty(), Reservation::empty()));
        };
        let reserved = usize::try_from(half)
            .ok()
            .and_then(|half| whole.split(half))
            .ok_or(BudgetRefused::Busy)?;
        let reservation = Reservation::holding(reserved, half);
        Ok((
            Permit {
                whole: Some(whole),
                reserved: None,
            },
            reservation,
        ))
    }

    /// `units` taken from the whole, or nothing for none.
    async fn acquire(&self, units: u64) -> Result<Option<OwnedSemaphorePermit>, BudgetRefused> {
        if units == 0 {
            return Ok(None);
        }
        if units > self.total {
            return Err(BudgetRefused::TooLarge);
        }
        let units = u32::try_from(units).map_err(|_| BudgetRefused::TooLarge)?;
        match tokio::time::timeout(
            self.wait,
            Arc::clone(&self.semaphore).acquire_many_owned(units),
        )
        .await
        {
            Ok(Ok(permit)) => Ok(Some(permit)),
            Ok(Err(_closed)) => Err(BudgetRefused::Busy),
            Err(_waited) => Err(BudgetRefused::Busy),
        }
    }
}

/// Memory that is held, and is given back when this is dropped.
///
/// It is tied to the bytes it counts: [`crate::places::Budgeted`] hands it on as the
/// owner of the bytes it returns, so it goes back when the last clone of those bytes
/// is dropped, the body of an HTTP response (a [`crate::send::Bounded`]) included.
#[derive(Debug)]
pub struct Permit {
    whole: Option<OwnedSemaphorePermit>,
    reserved: Option<Taken>,
}

impl Permit {
    fn empty() -> Self {
        Self {
            whole: None,
            reserved: None,
        }
    }

    /// How many bytes this permit counts, in whole units of 1 KiB.
    #[must_use]
    pub fn counted(&self) -> u64 {
        let whole = self
            .whole
            .as_ref()
            .map_or(0, |permit| permit.num_permits() as u64);
        let reserved = self
            .reserved
            .as_ref()
            .map_or(0, |taken| u64::from(taken.units));
        whole.saturating_add(reserved).saturating_mul(UNIT)
    }
}

/// What a request has set aside for the reads of its use case.
///
/// Made by [`Budget::reserve`], and in force only inside [`Reservation::scope`].
#[derive(Clone, Debug)]
pub struct Reservation {
    pool: Arc<Pool>,
}

#[derive(Debug)]
struct Pool {
    left: Mutex<u32>,
    /// The memory taken from the whole for the reservation. It goes back to the
    /// whole when the reservation and every permit taken from it are gone.
    _held: Option<OwnedSemaphorePermit>,
}

/// A part of a reservation that a [`Permit`] holds, given back on drop.
#[derive(Debug)]
struct Taken {
    pool: Arc<Pool>,
    units: u32,
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut left = self
            .pool
            .left
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *left = left.saturating_add(self.units);
    }
}

tokio::task_local! {
    static RESERVATION: Reservation;
}

impl Reservation {
    fn empty() -> Self {
        Self {
            pool: Arc::new(Pool {
                left: Mutex::new(0),
                _held: None,
            }),
        }
    }

    fn holding(held: OwnedSemaphorePermit, units: u64) -> Self {
        Self {
            pool: Arc::new(Pool {
                left: Mutex::new(u32::try_from(units).unwrap_or(u32::MAX)),
                _held: Some(held),
            }),
        }
    }

    /// Takes as much of `wanted` units as the reservation has, and says how many
    /// it lacks.
    fn take_up_to(&self, wanted: u64) -> (Option<Taken>, u64) {
        let mut left = self
            .pool
            .left
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let taken = u32::try_from(wanted).unwrap_or(u32::MAX).min(*left);
        *left -= taken;
        let lacking = wanted - u64::from(taken);
        let part = (taken > 0).then(|| Taken {
            pool: Arc::clone(&self.pool),
            units: taken,
        });
        (part, lacking)
    }

    /// How many bytes the reservation has left, in whole units of 1 KiB.
    #[must_use]
    pub fn left(&self) -> u64 {
        let left = self
            .pool
            .left
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        u64::from(*left).saturating_mul(UNIT)
    }

    /// Runs `future` with this reservation in force: [`Budget::take`] inside it
    /// takes from here first. The reservation is not passed on to a task that
    /// `future` spawns.
    pub async fn scope<F: Future>(self, future: F) -> F::Output {
        RESERVATION.scope(self, future).await
    }
}
