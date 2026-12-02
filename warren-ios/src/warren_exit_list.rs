//! The signed exit list as the iOS tunnel judges it before it dials.
//!
//! The engine dials what the signed multihop directory names, and the
//! directory names every node the operator published, drained, dead and
//! evicted ones included. The signed exit list (`GET /v2/exits`) is what says
//! which of them serve, so the tunnel holds the last one it read, with the
//! time of that read, in the App Group container: the extension does not live
//! long enough to keep it in memory, and a list loaded from a file must not
//! look as young as one read now. What the list withdraws is decided by the
//! contract's [`ListJudge`] alone.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use warren_discovery_core::{
    ListJudge, ListRead, ListVersion, NodeMarks, SignedError, verify_signed_relay_list,
};

/// The App Group file holding the list held: when it was read from the API,
/// unix seconds on the wall clock, on the first line, then its raw signed
/// body.
pub const LIST_FILE: &str = "warren-exit-list";

/// The App Group file holding the highest (generation, signed_at) of any list
/// held and that list's expiry, as `<generation> <signed_at> <expires_at>`:
/// an older list, validly signed, is not held again while the list that set
/// the mark is valid, whatever happened to the list file.
pub const HIGH_WATER_FILE: &str = "warren-exit-list.high-water";

/// Failure to take a fetched exit list.
#[derive(Debug, thiserror::Error)]
pub enum ExitListError {
    /// Signature, pin or format verification failed. `SignedError`'s
    /// Display is redacted, so surfacing it leaks no key material.
    #[error("exit list verification failed: {0}")]
    Verify(#[from] SignedError),
    /// The list is past its signed expiry: a replay, never held.
    #[error("exit list is expired")]
    Expired,
}

/// A verified signed exit list and when it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldExitList {
    listed: Vec<([u8; 32], NodeMarks)>,
    version: ListVersion,
    expires_at: u64,
    /// `None` when the time of the read is unknown.
    read_at_unix: Option<u64>,
}

impl HeldExitList {
    /// A list of `listed` nodes (key and marks), signed at `version`, expiring
    /// at `expires_at`, read at `read_at_unix`.
    #[must_use]
    pub fn new(
        listed: Vec<([u8; 32], NodeMarks)>,
        version: ListVersion,
        expires_at: u64,
        read_at_unix: Option<u64>,
    ) -> Self {
        Self {
            listed,
            version,
            expires_at,
            read_at_unix,
        }
    }

    /// The list in the signed body `raw`, verified against `server_pin`, with
    /// no read time yet. An expired list verifies: the judge says what its
    /// expiry withdraws.
    ///
    /// # Errors
    /// [`ExitListError::Verify`] when `raw` does not verify.
    pub fn verify(raw: &str, server_pin: &str) -> Result<Self, ExitListError> {
        let verified = verify_signed_relay_list(raw, Some(server_pin))?;
        let listed = verified
            .relays
            .relays()
            .iter()
            .map(|relay| (*relay.endpoint_id().as_bytes(), relay.marks()))
            .collect();
        Ok(Self::new(
            listed,
            verified.version(),
            verified.expires_at,
            None,
        ))
    }

    /// When this list was read from the API, unix seconds; `None` when
    /// unknown.
    #[cfg(test)]
    pub(crate) fn read_at_unix(&self) -> Option<u64> {
        self.read_at_unix
    }

    /// Seconds from the read of this list to `now_unix`; `u64::MAX` when the
    /// read time is unknown or later than now.
    #[must_use]
    pub fn age_secs(&self, now_unix: u64) -> u64 {
        list_age_secs(self.read_at_unix, now_unix)
    }

    /// How many of the exits `directory_keys` names this list carries.
    #[must_use]
    pub fn carries(&self, directory_keys: impl IntoIterator<Item = [u8; 32]>) -> usize {
        directory_keys
            .into_iter()
            .filter(|key| self.listed.iter().any(|(listed, _)| listed == key))
            .count()
    }

    /// The contract's judge of this list over the exits `directory_keys`
    /// names, at `now_unix`.
    #[must_use]
    pub fn judge(
        &self,
        directory_keys: impl IntoIterator<Item = [u8; 32]>,
        now_unix: u64,
    ) -> ListJudge {
        ListJudge::new(
            directory_keys,
            self.listed.iter().copied(),
            self.age_secs(now_unix),
            now_unix >= self.expires_at,
        )
    }
}

/// Seconds from a list's read at `read_at_unix` to `now_unix`; `u64::MAX`
/// when the read time is unknown or later than now. The one age rule, for
/// the judge and for the schedule of the reads alike.
#[must_use]
pub fn list_age_secs(read_at_unix: Option<u64>, now_unix: u64) -> u64 {
    read_at_unix.map_or(u64::MAX, |at| {
        ListRead::from_saved_wall(at).age_secs_at(ListRead::from_saved_wall(now_unix))
    })
}

/// The list held in the App Group, with the high-water mark of every list it
/// ever held.
///
/// The list file carries the read time on its first line and the signed body
/// after it, so the two are replaced together. The body is verified again at
/// every open, since the app process can write the container too; the read
/// time cannot be: a writer of the container can make a list it holds look
/// younger (keeping its stale marks believed for up to the API's 600 s
/// window) or older, and can roll the held list back to a validly signed one
/// that is still within the high-water mark's file, which it can also write.
/// It can never forge a withdrawal: every mark comes from a body the server
/// key signed.
#[derive(Debug)]
pub struct ExitListStore {
    dir: PathBuf,
    server_pin: String,
    held: Option<HeldExitList>,
    high_water: Option<Mark>,
}

/// The highest version held, binding until the list that set it expires.
///
/// A mark that bound for ever would leave a phone with no withdrawal at all
/// after one list of an inflated generation, or after the API's database was
/// restored to a lower one: every later list would be older. The multihop
/// directory avoids that by raising its mark only after a connect; a list has
/// no such proof, so its mark lapses with the list that set it. An older list
/// replayed after that is still refused if it is expired, which it is unless
/// the API signed it with a longer validity than the mark's.
#[derive(Debug, Clone, Copy)]
struct Mark {
    version: ListVersion,
    expires_at: u64,
}

impl ExitListStore {
    /// Opens the store in `dir`, reading the list held and the high-water
    /// mark once. A held list below the mark, or one that does not verify, is
    /// not held.
    #[must_use]
    pub fn open(dir: &Path, server_pin: &str) -> Self {
        let high_water = std::fs::read_to_string(dir.join(HIGH_WATER_FILE))
            .ok()
            .and_then(|mark| {
                let mut fields = mark.split_whitespace();
                Some(Mark {
                    version: ListVersion {
                        generation: fields.next()?.parse().ok()?,
                        signed_at: fields.next()?.parse().ok()?,
                    },
                    expires_at: fields.next()?.parse().ok()?,
                })
            });
        let held = std::fs::read_to_string(dir.join(LIST_FILE))
            .ok()
            .and_then(|stored| {
                let (read_at, raw) = stored.split_once('\n')?;
                let mut held = HeldExitList::verify(raw, server_pin).ok()?;
                held.read_at_unix = read_at.trim().parse().ok();
                Some(held)
            })
            .filter(|held| high_water.is_none_or(|mark| held.version >= mark.version));
        let held_mark = held.as_ref().map(|held| Mark {
            version: held.version,
            expires_at: held.expires_at,
        });
        let high_water = match (high_water, held_mark) {
            (Some(mark), Some(held)) if held.version > mark.version => Some(held),
            (mark, held) => mark.or(held),
        };
        Self {
            dir: dir.to_path_buf(),
            server_pin: server_pin.to_owned(),
            held,
            high_water,
        }
    }

    /// The list held, if any.
    #[must_use]
    pub fn held(&self) -> Option<&HeldExitList> {
        self.held.as_ref()
    }

    #[cfg(all(test, feature = "tunnel"))]
    pub(crate) fn hold_for_test(&mut self, list: HeldExitList) {
        self.high_water = Some(Mark {
            version: list.version,
            expires_at: list.expires_at,
        });
        self.held = Some(list);
    }

    /// Takes the signed body `raw` read from the API at `now_unix`: held,
    /// with that read time, when it is newer than every list held so far,
    /// or when it is the list held and that one's read time is unknown.
    /// Returns whether the list held or its read time changed; a list that is
    /// not newer is an answer all the same.
    ///
    /// # Errors
    /// [`ExitListError::Verify`] when `raw` does not verify,
    /// [`ExitListError::Expired`] when it is past its signed expiry; the list
    /// held stays.
    pub fn offer(&mut self, raw: &str, now_unix: u64) -> Result<bool, ExitListError> {
        let mut fresh = HeldExitList::verify(raw, &self.server_pin)?;
        if now_unix >= fresh.expires_at {
            return Err(ExitListError::Expired);
        }
        let floor = self
            .high_water
            .filter(|mark| now_unix < mark.expires_at)
            .map(|mark| mark.version);
        let newer = fresh.version.is_newer_than(floor);
        let same_with_no_read_time = self
            .held
            .as_ref()
            .is_some_and(|held| held.version == fresh.version && held.read_at_unix.is_none());
        if !newer && !same_with_no_read_time {
            return Ok(false);
        }
        fresh.read_at_unix = Some(now_unix);
        write_atomically(&self.dir.join(LIST_FILE), &format!("{now_unix}\n{raw}"));
        if newer {
            let mark = Mark {
                version: fresh.version,
                expires_at: fresh.expires_at,
            };
            write_atomically(
                &self.dir.join(HIGH_WATER_FILE),
                &format!(
                    "{} {} {}",
                    mark.version.generation, mark.version.signed_at, mark.expires_at
                ),
            );
            self.high_water = Some(mark);
        }
        self.held = Some(fresh);
        Ok(true)
    }
}

/// Best effort: a list that cannot be saved is read again at the next read.
fn write_atomically(path: &Path, contents: &str) {
    let mut staged = path.as_os_str().to_owned();
    staged.push(".staged");
    let staged = std::path::PathBuf::from(staged);
    if std::fs::write(&staged, contents).is_ok() && std::fs::rename(&staged, path).is_err() {
        let _ = std::fs::remove_file(&staged);
    }
}

/// What the tunnel is doing, for the schedule of the list's reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelPhase {
    /// A session carries traffic.
    Up,
    /// The user wants a tunnel and no session carries traffic: connecting,
    /// redialling, or waiting for a list that serves the pin.
    Down,
    /// No tunnel is wanted, or the session ended on a verdict no read of the
    /// list changes (an expiry, a ban, a revoked device).
    Unwanted,
}

/// When the tunnel reads the signed exit list, the desktop daemon's schedule.
///
/// A refusal asks for a read at once, then at most every 30 s once one was
/// answered; a failed read is asked for again 2, 4, 8, 16 then 30 s later,
/// each floor raised by up to half at random. While the tunnel the user wants
/// is down, the list is read 15 s and 45 s into the outage, every 15 s from
/// 60 s to 105 s, where the API's stale mark of a dead exit appears, every
/// 30 s to about 5 min, then every 2 min, each read moved by up to a fifth of
/// its gap; a read is skipped when another read was answered within its gap,
/// and a tunnel up for 15 s ends the outage. A connect on a list older than
/// 30 s reads it beside the dial, a tunnel up on a list an hour old reads it,
/// and a session off its pin reads it when the way back asks
/// ([`Self::pin_return_read`]). Reads never hold a dial back: the caller
/// reads beside the session.
#[derive(Debug, Default)]
pub struct ListReads {
    phase: Option<TunnelPhase>,
    /// Since when the tunnel the user wants has been down, with the index of
    /// the next read of that outage and its draw in `[0, 1)`.
    outage: Option<Outage>,
    /// Since when a session has carried traffic.
    up_since: Option<Instant>,
    /// A refusal asked for a read not handed out yet.
    refusal_wanted: bool,
    /// The last read a refusal asked for.
    refusal_read: Option<RefusalRead>,
    /// A connect asked for a read not handed out yet.
    connect_wanted: bool,
    /// The way back to a pin asked for a read not handed out yet.
    pin_return_wanted: bool,
    /// The read handed out and not answered yet, and why.
    in_flight: Option<(Instant, Reason)>,
    /// When a read the outage did not make was last answered.
    other_answered: Option<Instant>,
    /// When a read was last handed out.
    last_attempt: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
struct Outage {
    start: Instant,
    next: u32,
    /// Drawn when the read is first looked at.
    draw: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct RefusalRead {
    at: Instant,
    /// `None` while it runs.
    answered: Option<bool>,
    /// Reads that failed in a row, this one included once it failed.
    failures: u32,
    draw: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    Refusal,
    Connect,
    PinReturn,
    Outage,
    Aged,
}

/// Floor between two refusal reads once one was answered: every client of a
/// draining exit is refused at its redial rate, and their reads land on the
/// API during the rollout itself.
const REFUSAL_READ_EVERY: Duration = Duration::from_secs(30);
/// Floor after the first failed refusal read; doubled by each further
/// failure up to [`REFUSAL_RETRY_MAX`].
const REFUSAL_RETRY: Duration = Duration::from_secs(2);
const REFUSAL_RETRY_MAX: Duration = Duration::from_secs(30);
/// The first outage read.
const OUTAGE_FIRST_READ: Duration = Duration::from_secs(15);
/// The outage cadence outside the window where the stale mark appears.
const OUTAGE_READ_EVERY: Duration = Duration::from_secs(30);
/// The outage cadence from 60 s to 105 s, where the stale mark appears.
const OUTAGE_READ_EVERY_WHILE_EXPECTED: Duration = Duration::from_secs(15);
/// The cadence of a long outage, after about 5 min.
const OUTAGE_READ_EVERY_LATER: Duration = Duration::from_secs(120);
/// The share of an outage read's gap it may move by, either way.
const OUTAGE_SPREAD: f64 = 0.2;
/// A session up this long ends the outage.
const HELD_UP: Duration = Duration::from_secs(15);
/// A read unanswered this long counts as failed: the fetch gives up sooner.
const READ_WAIT: Duration = Duration::from_secs(20);
/// A list older than this is read beside a connect.
const CONNECT_READ_AGE_SECS: u64 = 30;
/// A list this old is read while a session carries traffic.
const AGED_READ_AGE_SECS: u64 = 3600;
/// Floor between two reads of an aged list, so a failing one is not asked
/// for at every tick.
const AGED_READ_EVERY: Duration = Duration::from_secs(120);

/// The gap before the outage read numbered `read`.
fn outage_gap_before(read: u32) -> Duration {
    match read {
        0 => OUTAGE_FIRST_READ,
        1 => OUTAGE_READ_EVERY,
        2..=5 => OUTAGE_READ_EVERY_WHILE_EXPECTED,
        6..=12 => OUTAGE_READ_EVERY,
        _ => OUTAGE_READ_EVERY_LATER,
    }
}

/// When the outage read numbered `read` is due from the outage's start, moved
/// by `draw` in `[0, 1)` over up to [`OUTAGE_SPREAD`] of its gap either way.
fn outage_due(read: u32, draw: f64) -> Duration {
    let nominal: Duration = (0..=read).map(outage_gap_before).sum();
    let spread = 2.0 * draw.clamp(0.0, 1.0) - 1.0;
    let moved = outage_gap_before(read).as_secs_f64() * OUTAGE_SPREAD * spread;
    Duration::from_secs_f64((nominal.as_secs_f64() + moved).max(0.0))
}

/// The floor before a refusal read after `failures` failed ones in a row,
/// raised by `draw` in `[0, 1)` times half of it.
fn refusal_retry_after(failures: u32, draw: f64) -> Duration {
    let base = REFUSAL_RETRY
        .saturating_mul(1 << failures.saturating_sub(1).min(8))
        .min(REFUSAL_RETRY_MAX);
    base.mul_f64(1.0 + 0.5 * draw.clamp(0.0, 1.0))
}

impl ListReads {
    /// No read asked for yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The tunnel is in `phase` at `now`.
    pub fn observe(&mut self, phase: TunnelPhase, now: Instant) {
        self.phase = Some(phase);
        match phase {
            TunnelPhase::Unwanted => {
                self.outage = None;
                self.up_since = None;
                self.refusal_wanted = false;
                self.connect_wanted = false;
                self.pin_return_wanted = false;
                // A read still out when the tunnel stopped answers nobody:
                // it must not hold the next session's first read back.
                self.in_flight = None;
            }
            TunnelPhase::Up => {
                let up_since = *self.up_since.get_or_insert(now);
                if now.saturating_duration_since(up_since) >= HELD_UP {
                    self.outage = None;
                }
            }
            TunnelPhase::Down => {
                self.up_since = None;
                if self.outage.is_none() {
                    self.outage = Some(Outage {
                        start: now,
                        next: 0,
                        draw: None,
                    });
                }
            }
        }
    }

    /// The way back to a pin the session left asks for a read (its pacing
    /// lives in `warren_pin_return`).
    pub fn pin_return_read(&mut self) {
        if self.phase != Some(TunnelPhase::Unwanted) {
            self.pin_return_wanted = true;
        }
    }

    /// An exit refused a dial of the session.
    pub fn refused(&mut self) {
        if self.phase != Some(TunnelPhase::Unwanted) {
            self.refusal_wanted = true;
        }
    }

    /// A session started dialling on a list read `list_age_secs` ago.
    pub fn connect_started(&mut self, list_age_secs: u64) {
        if list_age_secs > CONNECT_READ_AGE_SECS {
            self.connect_wanted = true;
        }
    }

    /// Whether to read the list at `now`, the list held being
    /// `list_age_secs` old. `jitter` draws in `[0, 1)`. A read handed out is
    /// reported with [`Self::answered`].
    pub fn take_due(
        &mut self,
        now: Instant,
        list_age_secs: u64,
        jitter: &mut dyn FnMut() -> f64,
    ) -> bool {
        if let Some((at, _)) = self.in_flight {
            if now.saturating_duration_since(at) < READ_WAIT {
                return false;
            }
            self.answered(false, now);
        }
        let Some(reason) = self.due_reason(now, list_age_secs, jitter) else {
            return false;
        };
        if reason == Reason::Refusal {
            self.refusal_wanted = false;
            let failures = self.refusal_read.map_or(0, |read| read.failures);
            self.refusal_read = Some(RefusalRead {
                at: now,
                answered: None,
                failures,
                draw: jitter(),
            });
        }
        if reason == Reason::Connect {
            self.connect_wanted = false;
        }
        if reason == Reason::PinReturn {
            self.pin_return_wanted = false;
        }
        self.in_flight = Some((now, reason));
        self.last_attempt = Some(now);
        true
    }

    fn due_reason(
        &mut self,
        now: Instant,
        list_age_secs: u64,
        jitter: &mut dyn FnMut() -> f64,
    ) -> Option<Reason> {
        let phase = self.phase?;
        if phase == TunnelPhase::Unwanted {
            return None;
        }
        if self.refusal_wanted && self.refusal_read_due(now) {
            return Some(Reason::Refusal);
        }
        if self.connect_wanted {
            return Some(Reason::Connect);
        }
        if self.pin_return_wanted {
            return Some(Reason::PinReturn);
        }
        if phase == TunnelPhase::Down && self.outage_read_due(now, jitter) {
            return Some(Reason::Outage);
        }
        let aged_floor_passed = self
            .last_attempt
            .is_none_or(|at| now.saturating_duration_since(at) >= AGED_READ_EVERY);
        if phase == TunnelPhase::Up && list_age_secs >= AGED_READ_AGE_SECS && aged_floor_passed {
            return Some(Reason::Aged);
        }
        None
    }

    fn refusal_read_due(&self, now: Instant) -> bool {
        match self.refusal_read {
            None => true,
            Some(read) => {
                let floor = if read.answered == Some(true) {
                    REFUSAL_READ_EVERY
                } else {
                    refusal_retry_after(read.failures, read.draw)
                };
                now.saturating_duration_since(read.at) >= floor
            }
        }
    }

    /// Whether the outage's next read is due at `now`; a due read another
    /// read answered within its gap is skipped.
    fn outage_read_due(&mut self, now: Instant, jitter: &mut dyn FnMut() -> f64) -> bool {
        let Some(outage) = self.outage.as_mut() else {
            return false;
        };
        let since = now.saturating_duration_since(outage.start);
        // Reads that fell due while a session was briefly up are one read now.
        while outage_due(outage.next + 1, 0.5) <= since {
            outage.next += 1;
        }
        let draw = *outage.draw.get_or_insert_with(&mut *jitter);
        if since < outage_due(outage.next, draw) {
            return false;
        }
        let gap = outage_gap_before(outage.next);
        outage.next += 1;
        outage.draw = None;
        let answered_within_gap = self
            .other_answered
            .is_some_and(|at| now.saturating_duration_since(at) < gap);
        !answered_within_gap
    }

    /// The read handed out last was answered (`ok`) or failed at `now`.
    pub fn answered(&mut self, ok: bool, now: Instant) {
        let Some((_, reason)) = self.in_flight.take() else {
            return;
        };
        if reason == Reason::Refusal
            && let Some(read) = self.refusal_read.as_mut()
        {
            read.answered = Some(ok);
            read.failures = if ok { 0 } else { read.failures + 1 };
        }
        if ok && reason != Reason::Outage {
            self.other_answered = Some(now);
        }
    }

    /// The session ended, for any reason: a read it handed out answers
    /// nobody, and must not hold the next session's first read back.
    pub fn session_ended(&mut self) {
        self.in_flight = None;
    }
}

#[cfg(test)]
mod reads_tests {
    use super::*;

    const AN_HOUR: u64 = 3600;
    /// The middle of the jitter range: no spread.
    const MID: f64 = 0.5;

    /// The seconds from `start` at which `reads` hands out a read over
    /// `secs`, ticking every second in `phase`, each read answered `ok` at
    /// once, the list held being as old as its last answered read.
    fn reads_over(
        reads: &mut ListReads,
        start: Instant,
        phase: TunnelPhase,
        secs: u64,
        ok: bool,
        jitter: f64,
    ) -> Vec<u64> {
        let mut at = Vec::new();
        for s in 0..=secs {
            let now = start + Duration::from_secs(s);
            reads.observe(phase, now);
            if reads.take_due(now, 0, &mut || jitter) {
                at.push(s);
                reads.answered(ok, now);
            }
        }
        at
    }

    #[test]
    fn a_refusal_asks_for_a_read_at_once() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);

        reads.refused();

        assert!(reads.take_due(start, 0, &mut || MID));
    }

    #[test]
    fn a_refusal_after_an_answered_read_waits_thirty_seconds() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);
        reads.refused();
        assert!(reads.take_due(start, 0, &mut || MID));
        reads.answered(true, start);

        reads.refused();

        assert!(!reads.take_due(start + Duration::from_secs(29), 0, &mut || MID));
        assert!(reads.take_due(start + Duration::from_secs(30), 0, &mut || MID));
    }

    #[test]
    fn failed_refusal_reads_back_off_2_4_8_16_then_30_seconds() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        let mut at = Vec::new();
        for s in 0..=120 {
            let now = start + Duration::from_secs(s);
            reads.observe(TunnelPhase::Up, now);
            // Refused at every dial, as a drained exit refuses.
            reads.refused();
            if reads.take_due(now, 0, &mut || 0.0) {
                at.push(s);
                reads.answered(false, now);
            }
        }

        assert_eq!(&at[..7], &[0, 2, 6, 14, 30, 60, 90]);
    }

    #[test]
    fn the_jitter_raises_a_refusal_floor_by_at_most_half() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);
        reads.refused();
        assert!(reads.take_due(start, 0, &mut || 0.99));
        reads.answered(false, start);
        reads.refused();

        // 2 s raised by 0.99 of half of it.
        assert!(!reads.take_due(start + Duration::from_millis(2_980), 0, &mut || 0.99));
        assert!(reads.take_due(start + Duration::from_millis(2_990), 0, &mut || 0.99));
    }

    #[test]
    fn an_outage_reads_where_the_stale_mark_of_a_dead_exit_appears() {
        let mut reads = ListReads::new();

        let at = reads_over(
            &mut reads,
            Instant::now(),
            TunnelPhase::Down,
            600,
            true,
            MID,
        );

        assert_eq!(
            at,
            [
                15, 45, 60, 75, 90, 105, 135, 165, 195, 225, 255, 285, 315, 435, 555
            ]
        );
    }

    #[test]
    fn an_outage_read_moves_by_at_most_a_fifth_of_its_gap() {
        let mut early = ListReads::new();
        let mut late = ListReads::new();

        let early = reads_over(&mut early, Instant::now(), TunnelPhase::Down, 55, true, 0.0);
        let late = reads_over(
            &mut late,
            Instant::now(),
            TunnelPhase::Down,
            55,
            true,
            0.999,
        );

        // 15 s and 45 s, moved by a fifth of 15 s and of 30 s either way.
        assert_eq!(early, [12, 39]);
        assert_eq!(late, [18, 51]);
    }

    #[test]
    fn an_outage_read_skips_when_another_read_was_answered_within_its_gap() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Down, start);
        // A refusal's read, answered 10 s into the outage.
        reads.refused();
        let ten = start + Duration::from_secs(10);
        assert!(reads.take_due(ten, 0, &mut || MID));
        reads.answered(true, ten);

        let at = reads_over(&mut reads, start, TunnelPhase::Down, 50, true, MID);

        assert_eq!(at, [45], "the read due at 15 s was answered 5 s before");
    }

    #[test]
    fn a_tunnel_up_for_fifteen_seconds_ends_the_outage() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads_over(&mut reads, start, TunnelPhase::Down, 20, true, MID);
        reads_over(
            &mut reads,
            start + Duration::from_secs(21),
            TunnelPhase::Up,
            15,
            true,
            MID,
        );

        let at = reads_over(
            &mut reads,
            start + Duration::from_secs(40),
            TunnelPhase::Down,
            20,
            true,
            MID,
        );

        assert_eq!(at, [15], "a new outage starts over");
    }

    #[test]
    fn a_tunnel_up_for_less_than_fifteen_seconds_keeps_the_outage_schedule() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads_over(&mut reads, start, TunnelPhase::Down, 20, true, MID);
        reads_over(
            &mut reads,
            start + Duration::from_secs(21),
            TunnelPhase::Up,
            5,
            true,
            MID,
        );

        let at = reads_over(
            &mut reads,
            start + Duration::from_secs(27),
            TunnelPhase::Down,
            20,
            true,
            MID,
        );

        assert_eq!(at, [18], "the read due 45 s into the outage");
    }

    #[test]
    fn a_read_in_flight_queues_no_other() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);
        reads.refused();
        assert!(reads.take_due(start, 0, &mut || MID));

        reads.connect_started(AN_HOUR);

        assert!(!reads.take_due(start + Duration::from_secs(1), AN_HOUR, &mut || MID));
    }

    #[test]
    fn a_read_left_out_by_a_stop_does_not_hold_the_next_sessions_read_back() {
        // A system stop (sleep, a network change) is not the user's: the
        // schedule keeps its state, but the read it cancelled is gone.
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);
        reads.refused();
        assert!(reads.take_due(start, 0, &mut || MID));

        reads.session_ended();
        reads.connect_started(AN_HOUR);

        assert!(reads.take_due(start + Duration::from_secs(1), AN_HOUR, &mut || MID));
    }

    #[test]
    fn a_connect_on_a_list_older_than_thirty_seconds_reads_it_once() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Down, start);

        reads.connect_started(31);

        assert!(reads.take_due(start, 31, &mut || MID));
        reads.answered(true, start);
        assert!(!reads.take_due(start + Duration::from_secs(1), 31, &mut || MID));
    }

    #[test]
    fn a_connect_on_a_list_read_thirty_seconds_ago_reads_nothing() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Down, start);

        reads.connect_started(30);

        assert!(!reads.take_due(start, 30, &mut || MID));
    }

    #[test]
    fn a_tunnel_up_on_a_list_an_hour_old_reads_it() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);

        assert!(!reads.take_due(start, AN_HOUR - 1, &mut || MID));
        assert!(reads.take_due(start, AN_HOUR, &mut || MID));
    }

    #[test]
    fn a_read_the_way_back_to_the_pin_asks_for_is_made_while_connected() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Up, start);

        reads.pin_return_read();

        assert!(reads.take_due(start, 0, &mut || MID));
    }

    #[test]
    fn a_read_left_unanswered_when_the_tunnel_stopped_holds_back_no_next_session() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Down, start);
        reads.refused();
        assert!(reads.take_due(start, 0, &mut || MID));
        reads.observe(TunnelPhase::Unwanted, start);

        reads.observe(TunnelPhase::Down, start + Duration::from_secs(1));
        reads.connect_started(AN_HOUR);

        assert!(reads.take_due(start + Duration::from_secs(1), AN_HOUR, &mut || MID));
    }

    #[test]
    fn a_tunnel_nobody_wants_reads_nothing() {
        let start = Instant::now();
        let mut reads = ListReads::new();
        reads.observe(TunnelPhase::Down, start);
        reads.refused();

        reads.observe(TunnelPhase::Unwanted, start);

        assert!(!reads.take_due(start + Duration::from_secs(600), AN_HOUR, &mut || MID));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use warren_discovery_core::warren_types::{ExitId, SigningKey, WarrenPubkey};
    use warren_discovery_core::{
        JsonEgress, JsonEndpoint, JsonListener, JsonLocation, JsonNode, sign_relay_list_v2,
    };

    const NOW: u64 = 1_700_000_500;
    const FAR_FUTURE: u64 = 4_000_000_000;

    fn node(seed: u8, stale: bool) -> JsonNode {
        JsonNode {
            id: hex::encode(WarrenPubkey::from_bytes([seed; 32]).as_bytes()),
            exit_id: ExitId::from_bytes([seed; 16]),
            location: JsonLocation {
                country: "nl".to_owned(),
                city: "Amsterdam".to_owned(),
            },
            weight: 100,
            active: true,
            egress: JsonEgress {
                ipv4: true,
                ipv6: false,
            },
            endpoints: vec![JsonEndpoint {
                addr: format!("198.51.100.{seed}"),
                family: "ipv4".to_owned(),
                listeners: vec![JsonListener {
                    port: 443,
                    transport: "quic".to_owned(),
                    alpn: "h3".to_owned(),
                }],
            }],
            cover_domain: None,
            port_forward: None,
            tcp_fallback: None,
            last_seen_unix: None,
            stale: Some(stale),
            name: None,
            provider: None,
            virt: None,
            asn: None,
            attestation_hex: None,
            relay_descriptor: None,
            exit_descriptor: None,
            edge_cert_sha256: None,
        }
    }

    fn server_key() -> SigningKey {
        SigningKey::from_bytes(&[0xab; 32])
    }

    pub(crate) fn pin() -> String {
        hex::encode(server_key().verifying_key().to_bytes())
    }

    /// A signed `/v2/exits` body of generation `generation`: exits 1 and 2,
    /// with exit 2 marked stale.
    pub(crate) fn body(generation: u64) -> String {
        body_expiring(generation, FAR_FUTURE)
    }

    fn body_expiring(generation: u64, expires_at: u64) -> String {
        let signed = sign_relay_list_v2(
            vec![node(1, false), node(2, true)],
            &server_key(),
            generation,
            NOW - 10,
            expires_at,
        );
        serde_json::to_string(&signed).expect("serialize")
    }

    fn store(dir: &Path) -> ExitListStore {
        ExitListStore::open(dir, &pin())
    }

    /// Whether the held list withdraws exit 2 (marked stale) at `now`.
    fn withdraws_the_stale_exit(held: &HeldExitList, now: u64) -> bool {
        !held
            .judge([[1; 32], [2; 32]], now)
            .candidacy(&[2; 32])
            .may_dial()
    }

    #[test]
    fn a_list_read_from_the_api_is_held_with_the_time_of_its_read() {
        let dir = tempfile::tempdir().expect("tempdir");

        assert!(store(dir.path()).offer(&body(5), NOW).expect("verifies"));

        let reopened = store(dir.path());
        let held = reopened.held().expect("held");
        assert_eq!(held.read_at_unix(), Some(NOW));
        assert_eq!(held.age_secs(NOW + 60), 60);
        assert!(withdraws_the_stale_exit(held, NOW + 60));
    }

    #[test]
    fn a_list_no_newer_than_the_one_held_renews_nothing() {
        // Re-serving the same list is no proof its marks are any younger.
        let dir = tempfile::tempdir().expect("tempdir");
        let mut lists = store(dir.path());
        lists.offer(&body(5), NOW).expect("verifies");

        assert!(!lists.offer(&body(5), NOW + 700).expect("verifies"));
        assert!(!lists.offer(&body(4), NOW + 700).expect("verifies"));

        let reopened = store(dir.path());
        let held = reopened.held().expect("held");
        assert_eq!(held.age_secs(NOW + 700), 700);
        assert!(!withdraws_the_stale_exit(held, NOW + 700));
    }

    #[test]
    fn a_newer_list_replaces_the_one_held_and_its_read_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut lists = store(dir.path());
        lists.offer(&body(5), NOW).expect("verifies");

        assert!(lists.offer(&body(6), NOW + 700).expect("verifies"));

        assert_eq!(
            store(dir.path()).held().expect("held").age_secs(NOW + 700),
            0
        );
    }

    #[test]
    fn a_list_that_does_not_verify_is_refused_and_the_one_held_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        store(dir.path()).offer(&body(5), NOW).expect("verifies");
        let other_pin = hex::encode(
            SigningKey::from_bytes(&[0xcd; 32])
                .verifying_key()
                .to_bytes(),
        );
        let mut foreign = ExitListStore::open(dir.path(), &other_pin);

        assert!(foreign.offer(&body(6), NOW + 60).is_err());

        let reopened = store(dir.path());
        assert_eq!(
            reopened.held().expect("held").age_secs(NOW + 60),
            60,
            "the list read first is held"
        );
    }

    #[test]
    fn a_list_past_its_signed_expiry_is_never_held() {
        // A replay of an old list, whose drains would withdraw exits that
        // serve again: refused even when nothing is held.
        let dir = tempfile::tempdir().expect("tempdir");

        assert!(matches!(
            store(dir.path()).offer(&body_expiring(5, NOW), NOW),
            Err(ExitListError::Expired)
        ));
        assert!(store(dir.path()).held().is_none());
    }

    #[test]
    fn a_list_older_than_one_held_before_is_refused_even_once_the_list_file_is_gone() {
        let dir = tempfile::tempdir().expect("tempdir");
        store(dir.path()).offer(&body(6), NOW).expect("verifies");
        std::fs::remove_file(dir.path().join(LIST_FILE)).expect("remove the list");

        assert!(
            !store(dir.path())
                .offer(&body(5), NOW + 10)
                .expect("verifies")
        );
        assert!(store(dir.path()).held().is_none());
    }

    #[test]
    fn a_mark_stops_binding_once_the_list_that_set_it_expires() {
        // A list of an inflated generation, or an API restored to a lower
        // one: lower generations are refused only while that list is valid.
        let dir = tempfile::tempdir().expect("tempdir");
        let mut lists = store(dir.path());
        lists
            .offer(&body_expiring(9, NOW + 100), NOW)
            .expect("verifies");

        assert!(!lists.offer(&body(5), NOW + 50).expect("verifies"));
        assert!(lists.offer(&body(5), NOW + 100).expect("verifies"));
    }

    #[test]
    fn a_held_file_rolled_back_below_the_high_water_is_not_held() {
        let dir = tempfile::tempdir().expect("tempdir");
        store(dir.path()).offer(&body(6), NOW).expect("verifies");
        std::fs::write(dir.path().join(LIST_FILE), format!("{NOW}\n{}", body(5)))
            .expect("write an older list");

        assert!(store(dir.path()).held().is_none());
    }

    #[test]
    fn a_tampered_held_file_is_not_held() {
        let dir = tempfile::tempdir().expect("tempdir");
        store(dir.path()).offer(&body(5), NOW).expect("verifies");
        let stored = std::fs::read_to_string(dir.path().join(LIST_FILE)).expect("read");
        std::fs::write(
            dir.path().join(LIST_FILE),
            stored.replace("\"active\":true", "\"active\":false"),
        )
        .expect("tamper");

        assert!(store(dir.path()).held().is_none());
    }

    #[test]
    fn a_list_past_its_expiry_withdraws_nothing_it_lists() {
        // The pin wins over a list nobody can refresh: a drain it carries no
        // longer holds once the list expired.
        let drained = NodeMarks {
            active: false,
            weight: 100,
            stale: false,
        };
        let held = |expires_at| {
            HeldExitList::new(
                vec![([1; 32], drained)],
                ListVersion {
                    generation: 1,
                    signed_at: NOW,
                },
                expires_at,
                Some(NOW),
            )
        };

        let live = held(NOW + 1).judge([[1; 32]], NOW).candidacy(&[1; 32]);
        let expired = held(NOW).judge([[1; 32]], NOW).candidacy(&[1; 32]);

        assert!(!live.may_dial());
        assert!(expired.may_dial());
    }

    /// The list held as an older build or a damaged write leaves it: the
    /// body with no read time.
    fn hold_with_no_read_time(dir: &Path, raw: &str) {
        std::fs::write(dir.join(LIST_FILE), format!("\n{raw}")).expect("write");
    }

    #[test]
    fn a_held_list_with_no_read_time_takes_the_same_list_read_now() {
        let dir = tempfile::tempdir().expect("tempdir");
        hold_with_no_read_time(dir.path(), &body(5));

        assert!(
            store(dir.path())
                .offer(&body(5), NOW + 700)
                .expect("verifies")
        );

        assert_eq!(
            store(dir.path()).held().expect("held").read_at_unix(),
            Some(NOW + 700)
        );
    }

    #[test]
    fn a_held_list_with_no_read_time_is_of_unknown_age() {
        let dir = tempfile::tempdir().expect("tempdir");
        hold_with_no_read_time(dir.path(), &body(5));

        let reopened = store(dir.path());
        let held = reopened.held().expect("held");

        assert_eq!(held.age_secs(NOW), u64::MAX);
        assert!(!withdraws_the_stale_exit(held, NOW));
    }

    #[test]
    fn a_list_counts_the_directory_exits_it_carries() {
        let held = HeldExitList::verify(&body(5), &pin()).expect("verifies");

        assert_eq!(held.carries([[1; 32], [2; 32], [9; 32]]), 2);
    }

    #[test]
    fn a_list_read_later_than_now_is_of_unknown_age() {
        // A clock stepped back since the read: the list must not look young
        // to the judge nor to the schedule of the reads.
        assert_eq!(list_age_secs(Some(NOW + 10), NOW), u64::MAX);
        assert_eq!(list_age_secs(None, NOW), u64::MAX);
        assert_eq!(list_age_secs(Some(NOW - 10), NOW), 10);
    }
}
