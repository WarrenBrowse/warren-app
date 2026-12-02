//! When the Android client reads the signed exit list again: the shared
//! schedules of [`warren_list_reads`], in the shapes the Kotlin layer calls
//! across JNI, and the count of dial refusals it reads to start them.
//!
//! The Kotlin layer runs the timers (it owns the tunnel lifecycle and the
//! catalogue); the timings are the desktop daemon's, from the one crate both
//! clients depend on.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use warren_list_reads::refusal::LastRead;

/// Dial refusals the engine reported in this process (a maintenance drain
/// closing the setup), whatever node refused. Kotlin reads it with each
/// status and reads the list when it moves.
static REFUSALS: AtomicU64 = AtomicU64::new(0);

/// Whether the session status the engine publishes says a tunnel carries
/// traffic: connected, or connected to an exit that announced it is leaving.
/// The outside reads connect only while it does not, asked just before each
/// connect, so a read the schedule started as the tunnel came up is not sent
/// beside it: the status is stored by the engine the moment it connects,
/// before any Kotlin wake.
pub(crate) fn status_carries_traffic(status: i32) -> bool {
    status == crate::redial::SessionStatus::Connected as i32
        || status == crate::redial::SessionStatus::ExitLeaving as i32
}

/// Counts one dial refusal.
pub(crate) fn note_refusal() {
    REFUSALS.fetch_add(1, Ordering::Relaxed);
}

/// The dial refusals counted so far.
pub(crate) fn refusals() -> u64 {
    REFUSALS.load(Ordering::Relaxed)
}

/// Milliseconds from the start of an outage to the read numbered `read` (0
/// for the first), `jitter` from -1 to 1 moving it by up to a fifth of its
/// gap ([`warren_list_reads::outage::due`]).
pub(crate) fn outage_read_due_ms(read: i32, jitter: f64) -> i64 {
    millis(warren_list_reads::outage::due(
        u32::try_from(read).unwrap_or(0),
        jitter,
    ))
}

/// Milliseconds between the read numbered `read` and the one before it, the
/// window in which another read's answer makes it redundant.
pub(crate) fn outage_read_gap_ms(read: i32) -> i64 {
    millis(warren_list_reads::outage::gap_before(
        u32::try_from(read).unwrap_or(0),
    ))
}

/// Milliseconds a tunnel must stay up to end an outage
/// ([`warren_list_reads::outage::HELD_UP`]); one that drops sooner keeps the
/// outage's schedule.
pub(crate) fn outage_held_up_ms() -> i64 {
    millis(warren_list_reads::outage::HELD_UP)
}

/// Whether a refusal asks for a read ([`warren_list_reads::refusal::read_due`]),
/// given the last read a refusal asked for: `elapsed_ms` ago, `answered` -1
/// while it runs, 0 when it failed, 1 when it was answered, after `failures`
/// failed ones in a row, drawn `jitter` in `[0, 1)`. `elapsed_ms` below zero
/// is no read yet.
pub(crate) fn refusal_read_due(elapsed_ms: i64, answered: i32, failures: i32, jitter: f64) -> bool {
    let last = u64::try_from(elapsed_ms).ok().map(|elapsed| LastRead {
        elapsed: Duration::from_millis(elapsed),
        answered: match answered {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        },
        failures: u32::try_from(failures).unwrap_or(0),
        jitter,
    });
    warren_list_reads::refusal::read_due(last)
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outage_is_read_on_the_desktop_schedule() {
        let due: Vec<i64> = (0..8).map(|read| outage_read_due_ms(read, 0.0)).collect();
        assert_eq!(
            due,
            vec![
                15_000, 45_000, 60_000, 75_000, 90_000, 105_000, 135_000, 165_000
            ]
        );
        assert_eq!(
            outage_read_due_ms(0, 1.0),
            18_000,
            "a fifth of the gap later"
        );
        assert_eq!(outage_read_gap_ms(3), 15_000);
        assert_eq!(outage_held_up_ms(), 15_000);
        assert_eq!(outage_read_gap_ms(20), 120_000);
    }

    #[test]
    fn a_refusal_reads_at_once_then_on_the_shared_floors() {
        assert!(refusal_read_due(-1, -1, 0, 0.0), "no read yet");
        assert!(!refusal_read_due(29_000, 1, 0, 0.0), "answered 29 s ago");
        assert!(refusal_read_due(30_000, 1, 0, 0.0));
        assert!(
            !refusal_read_due(3_999, 0, 2, 0.0),
            "the second failure waits 4 s"
        );
        assert!(refusal_read_due(4_000, 0, 2, 0.0));
        assert!(!refusal_read_due(1_000, -1, 0, 0.0), "one still running");
    }

    #[test]
    fn only_a_connected_session_carries_traffic() {
        use crate::redial::SessionStatus;
        for status in [SessionStatus::Connected, SessionStatus::ExitLeaving] {
            assert!(status_carries_traffic(status as i32), "{status:?}");
        }
        for status in [
            SessionStatus::Disconnected,
            SessionStatus::Connecting,
            SessionStatus::Reconnecting,
            SessionStatus::Unauthorized,
            SessionStatus::Banned,
        ] {
            assert!(!status_carries_traffic(status as i32), "{status:?}");
        }
    }

    #[test]
    fn each_refusal_is_counted() {
        let before = refusals();
        note_refusal();
        note_refusal();
        assert!(refusals() >= before + 2);
    }
}
