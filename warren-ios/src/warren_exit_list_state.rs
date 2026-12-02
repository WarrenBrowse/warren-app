//! What the tunnel keeps of the signed exit list across sessions: the list
//! held and the time of the last good read, the schedule of the reads, and the
//! way back to a pin a session left because the list withdrew it.
//!
//! One per extension process, behind the FFI: a restart of the session keeps
//! all of it, and only the user's stop ends the way back. Pure logic over
//! clocks passed in, so the session start, the poll and the verdict are
//! tested on the host.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::warren_exit_list::{ExitListStore, HeldExitList, ListReads, TunnelPhase};
use crate::warren_multihop_directory::{
    EntryProbe, ListedSession, Pin, PinEntry, PinReturnPacing, SessionCircuit, pin_serves,
    select_session_circuit, unserved_exits, withdrawn_exits,
};
use warren_discovery_core::{RttCache, VerifiedMultiHopDirectory};

/// A read that succeeded this recently is fresh: the one rule for the
/// verdict a read answers and for the session start that read asks for.
pub const FRESH_READ_SECS: u64 = 30;

/// See the module documentation.
pub struct ExitListState {
    reads: ListReads,
    store: Option<(PathBuf, ExitListStore)>,
    pin_return: PinReturnPacing,
    /// When the way back to the pin reads the list next.
    pin_poll: Option<tokio::time::Instant>,
    /// When a read of the list last succeeded, unix seconds.
    last_read_ok_unix: Option<u64>,
}

impl ExitListState {
    /// Nothing held, nothing scheduled.
    #[must_use]
    pub fn new() -> Self {
        Self {
            reads: ListReads::new(),
            store: None,
            pin_return: PinReturnPacing::default(),
            pin_poll: None,
            last_read_ok_unix: None,
        }
    }

    /// Holds the list of the App Group directory `dir`, opened once per
    /// directory.
    pub fn open(&mut self, dir: Option<&Path>, server_pin: &str) {
        match dir {
            Some(dir) if self.store.as_ref().is_none_or(|(open, _)| open != dir) => {
                self.store = Some((dir.to_path_buf(), ExitListStore::open(dir, server_pin)));
            }
            Some(_) => {}
            None => self.store = None,
        }
    }

    /// The list held, if any.
    #[must_use]
    pub fn held(&self) -> Option<&HeldExitList> {
        self.store.as_ref().and_then(|(_, store)| store.held())
    }

    /// Seconds since the list held was read; `u64::MAX` with none.
    #[must_use]
    pub fn list_age_secs(&self, now_unix: u64) -> u64 {
        self.held().map_or(u64::MAX, |held| held.age_secs(now_unix))
    }

    /// Whether a read of the list succeeded within [`FRESH_READ_SECS`].
    #[must_use]
    pub fn read_fresh(&self, now_unix: u64) -> bool {
        self.last_read_ok_unix.is_some_and(|at| {
            now_unix
                .checked_sub(at)
                .is_some_and(|age| age < FRESH_READ_SECS)
        })
    }

    /// Whether a session runs outside the pin the user chose.
    #[cfg(test)]
    fn is_off_pin(&self) -> bool {
        self.pin_return.is_off_pin()
    }

    /// An exit refused a dial: the list is read, it alone moves the exit.
    pub fn refused(&mut self) {
        self.reads.refused();
    }

    /// The circuit a session start dials for `pin`, with the way back: off
    /// the pin, the pin is tried only once it has served for the whole hold,
    /// and then only among the exits the list shows serving.
    pub fn select_for_session(
        &mut self,
        dir: &VerifiedMultiHopDirectory,
        pin: &Pin,
        entry_rtt: &RttCache,
        now_unix: u64,
        now: tokio::time::Instant,
        reachable: EntryProbe,
    ) -> SessionCircuit {
        let age = self.list_age_secs(now_unix);
        self.reads.connect_started(age);
        let fresh = self.read_fresh(now_unix);
        let held = self.store.as_ref().and_then(|(_, store)| store.held());
        let withdrawn = withdrawn_exits(dir, held, now_unix);
        let unserved = unserved_exits(dir, held, now_unix);
        let mut entry = PinEntry::Dial;
        if self.pin_return.is_off_pin() {
            let serves = pin_serves(dir, pin, &unserved, reachable);
            entry = match self.pin_return.decide(pin, serves, fresh, now) {
                warren_pin_return::Pace::Stay | warren_pin_return::Pace::Hold(_) => PinEntry::Hold,
                warren_pin_return::Pace::Return => PinEntry::Return(&unserved),
                warren_pin_return::Pace::Free => PinEntry::Dial,
            };
        }
        let selected =
            select_session_circuit(dir, pin, entry_rtt, now_unix, &withdrawn, entry, reachable);
        match &selected {
            SessionCircuit::WithinPin(_) if self.pin_return.is_off_pin() => {
                self.pin_return.returned(now);
                self.pin_poll = None;
            }
            SessionCircuit::OutsidePin { .. } if !self.pin_return.is_off_pin() => {
                self.pin_return.left_pin(pin.clone(), now);
            }
            _ => {}
        }
        selected
    }

    /// One poll: whether to read the list now. `phase` is `None` while no
    /// session exists, which a restart passes through: that changes nothing.
    pub fn tick(
        &mut self,
        phase: Option<TunnelPhase>,
        now: Instant,
        now_unix: u64,
        tick: tokio::time::Instant,
        jitter: &mut dyn FnMut() -> f64,
    ) -> bool {
        let Some(phase) = phase else {
            return false;
        };
        self.reads.observe(phase, now);
        match self.pin_return.poll_deadline(self.pin_poll, tick, jitter()) {
            Some(at) if at <= tick => {
                self.reads.pin_return_read();
                self.pin_poll = None;
            }
            deadline => self.pin_poll = deadline,
        }
        let age = self.list_age_secs(now_unix);
        self.reads.take_due(now, age, jitter)
    }

    /// The user stopped the tunnel: no read is wanted, and a pin left for
    /// maintenance is the pin again at the next connect, with no hold.
    pub fn user_stopped(&mut self, now: Instant) {
        self.reads.observe(TunnelPhase::Unwanted, now);
        self.pin_return = PinReturnPacing::default();
        self.pin_poll = None;
    }

    /// The session ended, for any reason: the read it had out is dropped.
    pub fn session_ended(&mut self) {
        self.reads.session_ended();
    }

    /// The read handed out was answered with `raw`, or failed (`None`).
    /// Returns whether it was answered with a list that verifies and is not
    /// expired.
    pub fn answered(&mut self, raw: Option<&str>, now: Instant, now_unix: u64) -> bool {
        let ok = match (raw, self.store.as_mut()) {
            (Some(raw), Some((_, store))) => match store.offer(raw, now_unix) {
                Ok(_) => true,
                Err(e) => {
                    // Redacted Display: no key material.
                    tracing::warn!(error = %e, "Warren exit list refused; keeping the one held");
                    false
                }
            },
            _ => false,
        };
        self.reads.answered(ok, now);
        if ok {
            self.last_read_ok_unix = Some(now_unix);
        }
        ok
    }

    /// Whether `session` must be selected again under the list held now.
    pub fn select_again(
        &mut self,
        session: &ListedSession,
        now_unix: u64,
        now: tokio::time::Instant,
    ) -> bool {
        let fresh = self.read_fresh(now_unix);
        let held = self.store.as_ref().and_then(|(_, store)| store.held());
        session.select_again(held, now_unix, &mut self.pin_return, fresh, now)
    }

    #[cfg(test)]
    fn hold_for_test(&mut self, dir: &Path, list: HeldExitList, read_ok_unix: u64) {
        let mut store = ExitListStore::open(dir, "");
        store.hold_for_test(list);
        self.store = Some((dir.to_path_buf(), store));
        self.last_read_ok_unix = Some(read_ok_unix);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warren_multihop_directory::tests::{
        DRAINED, NOW, SERVES, every_entry, four_exits, list_of, one_hop_pin, running,
    };
    use std::time::Duration;

    fn exit_of(selected: &SessionCircuit) -> Option<(u8, bool)> {
        match selected {
            SessionCircuit::WithinPin(c) => Some((c.exit.exit_id.as_bytes()[0], false)),
            SessionCircuit::OutsidePin { circuit, .. } => {
                Some((circuit.exit.exit_id.as_bytes()[0], true))
            }
            _ => None,
        }
    }

    /// A state whose NL pin was left: every NL exit drained, then the session
    /// started outside it.
    fn off_the_nl_pin(dir: &Path, t0: tokio::time::Instant) -> ExitListState {
        let mut state = ExitListState::new();
        state.hold_for_test(
            dir,
            list_of(
                &[(1, SERVES), (3, DRAINED), (5, DRAINED), (7, SERVES)],
                Some(NOW),
            ),
            NOW,
        );
        let left = state.select_for_session(
            &four_exits(),
            &one_hop_pin("nl"),
            &RttCache::new(),
            NOW,
            t0,
            every_entry,
        );
        assert_eq!(exit_of(&left).map(|(_, outside)| outside), Some(true));
        state
    }

    fn serving_everywhere(read_at: u64) -> HeldExitList {
        list_of(
            &[(1, SERVES), (3, SERVES), (5, SERVES), (7, SERVES)],
            Some(read_at),
        )
    }

    #[test]
    fn a_poll_with_no_session_changes_nothing() {
        // A restart leaves the handle empty for a moment, and a poll can land
        // there: it must not read as the user's stop.
        let dir = tempfile::tempdir().expect("tempdir");
        let t0 = tokio::time::Instant::now();
        let mut state = off_the_nl_pin(dir.path(), t0);

        let due = state.tick(None, Instant::now(), NOW, t0, &mut || 0.5);

        assert!(!due);
        assert!(state.is_off_pin(), "the way back survives a restart");
    }

    #[test]
    fn the_users_stop_ends_the_way_back_to_the_pin() {
        let dir = tempfile::tempdir().expect("tempdir");
        let t0 = tokio::time::Instant::now();
        let mut state = off_the_nl_pin(dir.path(), t0);

        state.user_stopped(Instant::now());

        assert!(!state.is_off_pin());
    }

    #[test]
    fn a_session_start_returns_to_the_pin_only_once_it_served_for_the_hold() {
        let dir = tempfile::tempdir().expect("tempdir");
        let t0 = tokio::time::Instant::now();
        let mut state = off_the_nl_pin(dir.path(), t0);
        let start = |state: &mut ExitListState, secs: u64| {
            state.hold_for_test(dir.path(), serving_everywhere(NOW + secs), NOW + secs);
            state.select_for_session(
                &four_exits(),
                &one_hop_pin("nl"),
                &RttCache::new(),
                NOW + secs,
                t0 + Duration::from_secs(secs),
                every_entry,
            )
        };

        let first = start(&mut state, 10);
        let after_the_hold = start(&mut state, 70);

        assert_eq!(first.as_ref_exit(), Some(true), "held outside the pin");
        assert_eq!(after_the_hold.as_ref_exit(), Some(false), "back on the pin");
        assert!(!state.is_off_pin());
    }

    #[test]
    fn a_session_start_after_the_hold_with_no_fresh_read_stays_outside() {
        let dir = tempfile::tempdir().expect("tempdir");
        let t0 = tokio::time::Instant::now();
        let mut state = off_the_nl_pin(dir.path(), t0);
        state.hold_for_test(dir.path(), serving_everywhere(NOW + 10), NOW + 10);
        state.select_for_session(
            &four_exits(),
            &one_hop_pin("nl"),
            &RttCache::new(),
            NOW + 10,
            t0 + Duration::from_secs(10),
            every_entry,
        );

        // The last good read is 60 s old at the end of the hold.
        let late = state.select_for_session(
            &four_exits(),
            &one_hop_pin("nl"),
            &RttCache::new(),
            NOW + 70,
            t0 + Duration::from_secs(70),
            every_entry,
        );

        assert_eq!(late.as_ref_exit(), Some(true));
    }

    #[test]
    fn a_list_read_that_is_not_newer_still_counts_as_a_fresh_read() {
        use crate::warren_exit_list::tests::{body, pin};
        let dir = tempfile::tempdir().expect("tempdir");
        let mut state = ExitListState::new();
        state.open(Some(dir.path()), &pin());
        assert!(state.answered(Some(&body(5)), Instant::now(), NOW));

        assert!(state.answered(Some(&body(5)), Instant::now(), NOW + 100));

        assert!(state.read_fresh(NOW + 100 + FRESH_READ_SECS - 1));
        assert!(!state.read_fresh(NOW + 100 + FRESH_READ_SECS));
    }

    #[test]
    fn a_session_that_ends_drops_the_read_it_had_out() {
        let mut state = ExitListState::new();
        let now = Instant::now();
        let t0 = tokio::time::Instant::now();
        state.refused();
        assert!(state.tick(Some(TunnelPhase::Down), now, NOW, t0, &mut || 0.5));

        state.session_ended();
        state.refused();

        // Past the refusal backoff, inside the wait for an answer.
        let later = now + Duration::from_secs(5);
        assert!(state.tick(Some(TunnelPhase::Down), later, NOW, t0, &mut || 0.5));
    }

    #[test]
    fn a_refusal_asks_the_next_poll_for_a_read() {
        let mut state = ExitListState::new();
        let now = Instant::now();
        let t0 = tokio::time::Instant::now();
        // Down for a second: no outage read is due yet.
        assert!(!state.tick(Some(TunnelPhase::Down), now, NOW, t0, &mut || 0.5));

        state.refused();

        assert!(state.tick(Some(TunnelPhase::Down), now, NOW, t0, &mut || 0.5));
    }

    #[test]
    fn a_read_that_withdraws_the_exit_in_use_selects_the_session_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut state = ExitListState::new();
        state.hold_for_test(
            dir.path(),
            list_of(
                &[(1, SERVES), (3, DRAINED), (5, SERVES), (7, SERVES)],
                Some(NOW),
            ),
            NOW,
        );

        let again = state.select_again(&running("nl", 3), NOW, tokio::time::Instant::now());

        assert!(again);
    }

    trait ExitSide {
        fn as_ref_exit(&self) -> Option<bool>;
    }

    impl ExitSide for SessionCircuit {
        /// `Some(true)` outside the pin, `Some(false)` in it.
        fn as_ref_exit(&self) -> Option<bool> {
            exit_of(self).map(|(_, outside)| outside)
        }
    }
}
