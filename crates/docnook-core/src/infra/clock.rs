//! [`SystemClock`]: the [`Clock`] of the machine the code runs on.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::app::Clock;
use crate::domain::Timestamp;

/// The system's wall clock, in milliseconds since the Unix epoch.
///
/// A time before the epoch is a negative number of milliseconds, not zero, so
/// that a clock set to the past is read as it is. A reading too large for a
/// [`Timestamp`] is the largest one it holds. Whether the clock is right is
/// not known here; rule 10 of the model is what keeps a writer's entries in
/// order when it is not.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        let millis = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
            Err(before) => {
                i64::try_from(before.duration().as_millis()).map_or(i64::MIN, |millis| -millis)
            }
        };
        Timestamp::from_unix_millis(millis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_clock_is_after_the_epoch() {
        assert!(SystemClock.now() > Timestamp::from_unix_millis(0));
    }
}
