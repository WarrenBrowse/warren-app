//! The reads of the list while the tunnel the user wants is down.
//!
//! An exit that dies without a drain answers nothing: no refusal asks for the
//! list. The API marks the exit stale 61 to 91 s after it falls silent, and
//! the mark is what moves a pinned client off it (failed dials alone never
//! do). A tunnel is lost about 15 s into that silence, so the mark appears 45
//! to 75 s into the outage. The list is read 15 s and 45 s into the outage,
//! every 15 s from 60 s to 105 s, where the mark is expected, then every 30 s
//! to about 5 min, then every 2 min, each read moved by up to 20 % of its gap
//! so the clients of one dead exit do not all ask in the same second.

use std::time::Duration;

/// The first read after the tunnel went down.
pub const FIRST_READ: Duration = Duration::from_secs(15);
/// The cadence while the stale mark is not expected yet, and once the window
/// where it is expected is over; also how recent an answer skips a read.
pub const READ_EVERY: Duration = Duration::from_secs(30);
/// The cadence from 60 s to 105 s into the outage, where the mark appears.
pub const READ_EVERY_WHILE_EXPECTED: Duration = Duration::from_secs(15);
/// The cadence of a long outage, after about 5 min.
pub const READ_EVERY_LATER: Duration = Duration::from_secs(120);
/// A tunnel up this long ends the outage; one that goes down sooner keeps its
/// schedule.
pub const HELD_UP: Duration = Duration::from_secs(15);
/// The share of a read's gap it may move by, either way.
const SPREAD: f64 = 0.2;

/// The gap before the read numbered `read` (0 for the first) of one outage.
#[must_use]
pub fn gap_before(read: u32) -> Duration {
    match read {
        0 => FIRST_READ,
        1 => READ_EVERY,
        2..=5 => READ_EVERY_WHILE_EXPECTED,
        6..=12 => READ_EVERY,
        _ => READ_EVERY_LATER,
    }
}

/// When the read numbered `read` is due, from the start of the outage.
/// `jitter`, from -1 to 1, moves it by up to [`SPREAD`] of its gap; one that
/// is not a finite number moves nothing.
#[must_use]
pub fn due(read: u32, jitter: f64) -> Duration {
    let nominal: Duration = (0..=read).map(gap_before).sum();
    let jitter = if jitter.is_finite() { jitter.clamp(-1.0, 1.0) } else { 0.0 };
    let moved = gap_before(read).as_secs_f64() * SPREAD * jitter;
    Duration::from_secs_f64((nominal.as_secs_f64() + moved).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jitter_that_is_not_a_number_moves_nothing() {
        for jitter in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(due(0, jitter), FIRST_READ, "{jitter}");
        }
    }

    #[test]
    fn the_list_is_read_every_15_s_where_the_stale_mark_is_expected() {
        let at: Vec<u64> = (0..15).map(|read| due(read, 0.0).as_secs()).collect();
        assert_eq!(
            at,
            vec![
                15, 45, 60, 75, 90, 105, 135, 165, 195, 225, 255, 285, 315, 435, 555
            ]
        );
    }

    #[test]
    fn a_read_moves_by_at_most_a_fifth_of_its_gap() {
        assert_eq!(due(0, 1.0), Duration::from_secs(18));
        assert_eq!(due(0, -1.0), Duration::from_secs(12));
        assert_eq!(due(2, 1.0), Duration::from_secs(63));
        assert_eq!(due(13, -5.0), Duration::from_secs(435 - 24));
    }
}
