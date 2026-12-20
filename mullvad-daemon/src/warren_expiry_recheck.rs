//! Asks for the account's expiry again while a tunnel is wanted, so a
//! connected tunnel ends when the paid time does.
//!
//! The expiry is otherwise read once, when a connection attempt starts. A
//! tunnel already up when the time runs out, or when a refund moves the
//! expiry back, would carry on until its next reconnect, for as long as the
//! anonymous tokens held in advance last.

use std::future::Future;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::future::{AbortHandle, abortable};

use crate::warren_account_standing::POLL_INTERVAL;

/// The longest a wanted tunnel goes without asking for the expiry: the
/// standing poll cadence, so the API sees no new request rhythm.
pub(crate) const RECHECK_INTERVAL: Duration = POLL_INTERVAL;

/// How long after the expiry the check runs, so the answer it reads is
/// already past rather than equal to the clock.
const PAST_EXPIRY: Duration = Duration::from_secs(1);

/// How long from `now` the next check is due: just after the expiry when it
/// comes first, and never later than [`RECHECK_INTERVAL`], so an expiry the
/// server moves back is seen within one interval.
pub(crate) fn next_recheck_in(expiry: DateTime<Utc>, now: DateTime<Utc>) -> Duration {
    let until_expiry = (expiry - now).to_std().unwrap_or(Duration::ZERO);
    until_expiry
        .saturating_add(PAST_EXPIRY)
        .min(RECHECK_INTERVAL)
}

/// The one pending check, replaced whenever a newer expiry arms it.
#[derive(Default)]
pub(crate) struct ExpiryRecheck {
    job: Option<AbortHandle>,
}

impl ExpiryRecheck {
    /// Runs `check` once `delay` has passed, cancelling the check armed
    /// before. A check that fails (the API out of reach) runs again every
    /// [`RECHECK_INTERVAL`] until one answers: an answer re-arms through the
    /// expiry event it raises.
    pub(crate) fn arm<F, Fut>(&mut self, delay: Duration, check: F)
    where
        F: Fn() -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), ()>> + Send + 'static,
    {
        self.disarm();
        let due = tokio::time::Instant::now() + delay;
        let (job, handle) = abortable(async move {
            tokio::time::sleep_until(due).await;
            while check().await.is_err() {
                tokio::time::sleep(RECHECK_INTERVAL).await;
            }
        });
        tokio::spawn(job);
        self.job = Some(handle);
    }

    /// Cancels the pending check, if any.
    pub(crate) fn disarm(&mut self) {
        if let Some(job) = self.job.take() {
            job.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).expect("valid timestamp")
    }

    #[test]
    fn an_expiry_inside_the_interval_is_checked_just_after_it() {
        assert_eq!(next_recheck_in(at(30), at(0)), Duration::from_secs(31));
    }

    #[test]
    fn a_distant_expiry_is_checked_again_after_one_interval() {
        assert_eq!(next_recheck_in(at(2 * 86_400), at(0)), RECHECK_INTERVAL);
    }

    #[test]
    fn an_expiry_already_reached_is_checked_at_once() {
        assert_eq!(next_recheck_in(at(-5), at(0)), PAST_EXPIRY);
    }

    /// A check that counts its runs and answers from a script, `Ok` once the
    /// script runs out.
    fn counting_check(
        failures: usize,
    ) -> (
        Arc<AtomicUsize>,
        impl Fn() -> std::future::Ready<Result<(), ()>> + Send + 'static,
    ) {
        let runs = Arc::new(AtomicUsize::new(0));
        let counter = runs.clone();
        let check = move || {
            let run = counter.fetch_add(1, Ordering::SeqCst);
            std::future::ready(if run < failures { Err(()) } else { Ok(()) })
        };
        (runs, check)
    }

    async fn advance(by: Duration) {
        tokio::time::advance(by).await;
        tokio::task::yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_armed_check_runs_once_its_delay_has_passed() {
        let (runs, check) = counting_check(0);
        let mut recheck = ExpiryRecheck::default();
        recheck.arm(Duration::from_secs(30), check);

        advance(Duration::from_secs(29)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 0, "nothing before the delay");
        advance(Duration::from_secs(1)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        advance(RECHECK_INTERVAL * 3).await;
        assert_eq!(
            runs.load(Ordering::SeqCst),
            1,
            "an answered check is not repeated"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn arming_again_replaces_the_earlier_check() {
        let (first_runs, first) = counting_check(0);
        let (second_runs, second) = counting_check(0);
        let mut recheck = ExpiryRecheck::default();
        recheck.arm(Duration::from_secs(10), first);
        recheck.arm(Duration::from_secs(20), second);

        advance(Duration::from_secs(20)).await;
        assert_eq!(first_runs.load(Ordering::SeqCst), 0);
        assert_eq!(second_runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_disarmed_check_never_runs() {
        let (runs, check) = counting_check(0);
        let mut recheck = ExpiryRecheck::default();
        recheck.arm(Duration::from_secs(10), check);
        recheck.disarm();

        advance(Duration::from_secs(10)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_runs_again_after_one_interval_until_it_answers() {
        let (runs, check) = counting_check(1);
        let mut recheck = ExpiryRecheck::default();
        recheck.arm(Duration::from_secs(10), check);

        advance(Duration::from_secs(10)).await;
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        advance(RECHECK_INTERVAL).await;
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the failure is retried");
        advance(RECHECK_INTERVAL * 3).await;
        assert_eq!(
            runs.load(Ordering::SeqCst),
            2,
            "the answer ends the retries"
        );
    }
}
