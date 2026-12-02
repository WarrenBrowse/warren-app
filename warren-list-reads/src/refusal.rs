//! The reads of the list a dial refusal asks for.
//!
//! A client whose exit refuses it (a maintenance drain) has no circuit until
//! the signed list is read, so a refusal reads it at once. Every client of a
//! draining node is refused at its own backoff rate, and those reads land on
//! the API during the rollout itself: once a read was answered the next one
//! waits [`FETCH_INTERVAL`]; while the last one failed, the floor starts at
//! [`RETRY`], doubles with each failure in a row up to [`RETRY_MAX`], and has
//! up to half of it added at random, so the refused clients of a rollout do
//! not keep a degraded API answering them in step.

use std::time::Duration;

/// Floor between two reads asked for by refusals, once one was answered.
pub const FETCH_INTERVAL: Duration = Duration::from_secs(30);

/// Floor between two reads asked for by refusals while the last one was not
/// answered, before the first failure.
pub const RETRY: Duration = Duration::from_secs(2);

/// Ceiling of the floor between two failed reads.
pub const RETRY_MAX: Duration = Duration::from_secs(30);

/// The last read a refusal asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LastRead {
    /// Time since it was asked for.
    pub elapsed: Duration,
    /// `None` while it runs.
    pub answered: Option<bool>,
    /// Reads that failed in a row, this one included once it failed.
    pub failures: u32,
    /// Drawn in `[0, 1)` when the read is asked for: the share of half the
    /// floor added to it.
    pub jitter: f64,
}

/// The floor before a read after `failures` failed ones in a row.
#[must_use]
pub fn retry_after(failures: u32, jitter: f64) -> Duration {
    let base = RETRY
        .saturating_mul(1 << failures.saturating_sub(1).min(8))
        .min(RETRY_MAX);
    // A jitter that is not a finite number adds nothing (`mul_f64` panics on NaN).
    let jitter = if jitter.is_finite() { jitter.clamp(0.0, 1.0) } else { 0.0 };
    base.mul_f64(1.0 + 0.5 * jitter)
}

/// Whether a refusal asks for a read, given the last one a refusal asked for.
#[must_use]
pub fn read_due(last: Option<LastRead>) -> bool {
    match last {
        None => true,
        Some(read) if read.answered == Some(true) => read.elapsed >= FETCH_INTERVAL,
        Some(read) => read.elapsed >= retry_after(read.failures, read.jitter),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jitter_that_is_not_a_number_adds_nothing() {
        for jitter in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(retry_after(1, jitter), RETRY, "{jitter}");
        }
    }

    #[test]
    fn failed_reads_are_asked_for_again_after_2_4_8_16_then_30_s() {
        let floors: Vec<u64> = (1..=6).map(|f| retry_after(f, 0.0).as_secs()).collect();
        assert_eq!(floors, vec![2, 4, 8, 16, 30, 30]);
        assert_eq!(retry_after(0, 0.0), RETRY, "before the first failure");
    }

    #[test]
    fn a_floor_moves_by_up_to_half_of_itself() {
        assert_eq!(retry_after(3, 0.5), Duration::from_secs(10));
        assert_eq!(retry_after(5, 1.0), Duration::from_secs(45));
        assert_eq!(retry_after(5, 7.0), Duration::from_secs(45));
    }

    #[test]
    fn an_answered_read_holds_the_next_one_off_for_30_s() {
        let answered = |secs| LastRead {
            elapsed: Duration::from_secs(secs),
            answered: Some(true),
            failures: 0,
            jitter: 0.0,
        };
        assert!(read_due(None));
        assert!(!read_due(Some(answered(29))));
        assert!(read_due(Some(answered(30))));
    }

    #[test]
    fn a_failed_read_is_asked_for_again_after_its_floor() {
        let failed = |secs, failures| LastRead {
            elapsed: Duration::from_secs(secs),
            answered: Some(false),
            failures,
            jitter: 0.0,
        };
        assert!(!read_due(Some(failed(3, 2))));
        assert!(read_due(Some(failed(4, 2))));
    }
}
