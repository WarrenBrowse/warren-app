//! The way back to a location pin the Android session left: the pacing of the
//! list's re-reads while off the pin and the hold before the return, the
//! shared rule of [`warren_pin_return`] the desktop daemon and the SDK run,
//! in the shapes the Kotlin layer calls across JNI.
//!
//! A pinned location yields to a withdrawal the operator signed, for as long
//! as it lasts: when the signed list withdraws every usable exit of the pin,
//! the session connects elsewhere, and this rule says when it goes back.

use std::time::Duration;

use parking_lot::Mutex;
use tokio::time::Instant;
use warren_pin_return::{Pace, PinReturn};

/// The answer of [`decide`] when nothing holds the selection back.
pub(crate) const FREE: i64 = -1;
/// The answer of [`decide`] while the pin is still withdrawn.
pub(crate) const STAY: i64 = -2;
/// The answer of [`decide`] once the pin stayed servable for the whole hold.
pub(crate) const RETURN: i64 = -3;

/// The session's entry sits outside the entry country the user pinned: the
/// list withdrew every entry there, and the circuit took one elsewhere. The
/// desktop counts that as leaving the pin (its pin key carries the entry
/// country) and shows the same notice; Kotlin reads it on Connected.
static ENTRY_OUTSIDE_PIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether an entry in `entry_country` sits outside the pinned `wanted` entry
/// country: only a pinned (non-empty) country can be left.
pub(crate) fn entry_outside(wanted: Option<&str>, entry_country: &str) -> bool {
    wanted
        .map(str::trim)
        .is_some_and(|wanted| !wanted.is_empty() && !wanted.eq_ignore_ascii_case(entry_country))
}

/// Records the entry the circuit dials ([`entry_outside`]).
pub(crate) fn note_entry(wanted: Option<&str>, entry_country: &str) {
    ENTRY_OUTSIDE_PIN.store(
        entry_outside(wanted, entry_country),
        std::sync::atomic::Ordering::SeqCst,
    );
}

/// Whether the session's entry sits outside the pinned entry country.
#[cfg_attr(
    not(target_os = "android"),
    expect(dead_code, reason = "only the Android JNI exports call it")
)]
pub(crate) fn entry_outside_pin() -> bool {
    ENTRY_OUTSIDE_PIN.load(std::sync::atomic::Ordering::SeqCst)
}

/// The process's way back, keyed on the pin as Kotlin encodes it.
static PIN_RETURN: Mutex<Option<PinReturn<String>>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut PinReturn<String>) -> T) -> T {
    f(PIN_RETURN.lock().get_or_insert_with(PinReturn::default))
}

/// The session connected outside `pin`.
#[cfg_attr(
    not(target_os = "android"),
    expect(dead_code, reason = "only the Android JNI exports call it")
)]
pub(crate) fn left(pin: &str) {
    with(|rule| left_at(rule, pin, Instant::now()));
}

/// The session is back on its pin.
#[cfg_attr(
    not(target_os = "android"),
    expect(dead_code, reason = "only the Android JNI exports call it")
)]
pub(crate) fn returned() {
    with(|rule| rule.returned(Instant::now()));
}

/// What the session may do about `pin`, given whether the list held finds it
/// `servable` and whether that list was just read (`fresh`): [`FREE`],
/// [`STAY`], [`RETURN`], or the milliseconds the hold has left.
#[cfg_attr(
    not(target_os = "android"),
    expect(dead_code, reason = "only the Android JNI exports call it")
)]
pub(crate) fn decide(pin: &str, servable: bool, fresh: bool) -> i64 {
    with(|rule| decide_at(rule, pin, servable, fresh, Instant::now()))
}

/// Milliseconds to the next read of the list while off the pin, `jitter` in
/// `[0, 1)`; -1 when the session is on its pin.
#[cfg_attr(
    not(target_os = "android"),
    expect(dead_code, reason = "only the Android JNI exports call it")
)]
pub(crate) fn poll_delay_ms(jitter: f64) -> i64 {
    with(|rule| poll_delay_at(rule, Instant::now(), jitter))
}

/// `jitter` when it is a finite number, else the middle of `[0, 1)`: a NaN
/// crossing the bridge would panic the shared rule's `Duration::mul_f64`.
fn finite_jitter(jitter: f64) -> f64 {
    if jitter.is_finite() { jitter } else { 0.5 }
}

fn left_at(rule: &mut PinReturn<String>, pin: &str, now: Instant) {
    rule.left_pin(pin.to_owned(), now);
}

fn decide_at(
    rule: &mut PinReturn<String>,
    pin: &str,
    servable: bool,
    fresh: bool,
    now: Instant,
) -> i64 {
    match rule.decide(&pin.to_owned(), servable, fresh, now) {
        Pace::Free => FREE,
        Pace::Stay => STAY,
        Pace::Return => RETURN,
        Pace::Hold(left) => millis(left),
    }
}

fn poll_delay_at(rule: &mut PinReturn<String>, now: Instant, jitter: f64) -> i64 {
    rule.poll_deadline(None, now, finite_jitter(jitter))
        .map_or(-1, |at| millis(at.saturating_duration_since(now)))
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: &str = r#"{"kind":"country","country":"EE"}"#;

    #[test]
    fn off_the_pin_the_list_is_read_30_s_after_leaving_then_60_s_then_120_s() {
        let mut rule = PinReturn::default();
        let start = Instant::now();
        assert_eq!(poll_delay_at(&mut rule, start, 0.5), -1, "on its pin");

        left_at(&mut rule, PIN, start);

        let delays: Vec<i64> = (0..4)
            .map(|_| poll_delay_at(&mut rule, start, 0.5))
            .collect();
        assert_eq!(delays, vec![30_000, 60_000, 120_000, 120_000]);
        assert_eq!(
            poll_delay_at(&mut rule, start, 0.0),
            96_000,
            "moved by up to a fifth"
        );
    }

    #[test]
    fn only_a_pinned_entry_country_can_be_left() {
        assert!(entry_outside(Some("SE"), "FI"));
        assert!(
            !entry_outside(Some("se"), "SE"),
            "matched case-insensitively"
        );
        assert!(!entry_outside(None, "FI"), "nothing pinned");
        assert!(!entry_outside(Some("  "), "FI"), "a blank pin is none");
    }

    #[test]
    fn a_jitter_that_is_not_a_number_never_panics_the_poll() {
        let start = Instant::now();
        for jitter in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut rule = PinReturn::default();
            left_at(&mut rule, PIN, start);
            assert_eq!(poll_delay_at(&mut rule, start, jitter), 30_000, "{jitter}");
        }
    }

    #[test]
    fn the_session_returns_once_the_pin_stayed_servable_for_the_hold() {
        let mut rule = PinReturn::default();
        let start = Instant::now();
        left_at(&mut rule, PIN, start);

        assert_eq!(decide_at(&mut rule, PIN, false, true, start), STAY);
        assert_eq!(decide_at(&mut rule, PIN, true, true, start), 60_000);
        let held = start + Duration::from_secs(60);
        assert_eq!(
            decide_at(&mut rule, PIN, true, false, held),
            30_000,
            "a read must confirm it"
        );
        assert_eq!(decide_at(&mut rule, PIN, true, true, held), RETURN);
        assert_eq!(decide_at(&mut rule, "another pin", true, true, held), FREE);
    }

    #[test]
    fn a_pin_lost_again_soon_after_a_return_holds_twice_as_long() {
        let mut rule = PinReturn::default();
        let start = Instant::now();
        left_at(&mut rule, PIN, start);
        rule.returned(start + Duration::from_secs(120));

        let again = start + Duration::from_secs(180);
        left_at(&mut rule, PIN, again);

        assert_eq!(decide_at(&mut rule, PIN, true, true, again), 120_000);
    }
}
