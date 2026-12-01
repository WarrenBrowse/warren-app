//! The tunnel's consent path: the decorator on the default circuit's device,
//! the session and exit it follows, and the transport through which a
//! port-forward rule with a stable source port sends its mapping requests
//! from its own internal port.
//!
//! The decorator sits above the per-app router, so only the default
//! circuit's traffic reaches it: an application routed to another exit gets
//! no consenting mapping from it, and an application excluded from the
//! tunnel never reaches the tunnel device at all.

use std::net::Ipv4Addr;
use std::sync::Arc;

use parking_lot::Mutex;
use warrenguard_natpmp_client::GatewayTransport;
use warrenguard_natpmp_consent::{ConsentDevice, ConsentPath, Observations, TunnelSession};
use warrenguard_transport::supervisor::{ClientWatch, PreSwapCheckFn};
use warrenguard_transport_core::PacketDevice;

/// What tells one exit from another.
pub(crate) type ExitKey = [u8; 16];

/// The consent path of one tunnel. Dropping it ends the session: nothing is
/// injected or taken out afterwards.
pub(crate) struct ConsentSession {
    path: ConsentPath,
    /// The exit the last allowed overlap swap is moving to, so the session
    /// watch that reports the move does not count it a second time.
    expected: Arc<Mutex<Option<ExitKey>>>,
    /// Reports of new source ports, for the per-application trigger.
    _observations: Observations,
    follower: Option<tokio::task::JoinHandle<()>>,
}

impl ConsentSession {
    pub(crate) fn new() -> Self {
        let (path, observations) = ConsentPath::new();
        Self {
            path,
            expected: Arc::new(Mutex::new(None)),
            _observations: observations,
            follower: None,
        }
    }

    /// The default circuit's device, with the consent path on it.
    pub(crate) fn wrap<D: PacketDevice>(&self, device: D) -> ConsentDevice<D> {
        self.path.wrap(device)
    }

    /// Where a stable-source rule sends its requests: from its internal port,
    /// inside this tunnel.
    pub(crate) fn transport(&self) -> Arc<dyn GatewayTransport> {
        self.path.transport()
    }

    /// The tunnel carries packets from `tunnel_ip`.
    pub(crate) fn up(&self, tunnel_ip: Ipv4Addr) {
        self.path.session_up(TunnelSession::new(
            tunnel_ip,
            warrenguard_config::TUNNEL_GATEWAY_IP,
            warrenguard_config::TUNNEL_POOL_PREFIX,
        ));
    }

    /// `inner`, then, when the swap is allowed, the consent path is told the
    /// exit changes before the new session is published: a request queued for
    /// the old exit is never carried to the new one.
    pub(crate) fn pre_swap_check<T: Send + 'static>(
        &self,
        inner: Option<PreSwapCheckFn<T>>,
        exit_of: fn(&T) -> ExitKey,
    ) -> PreSwapCheckFn<T> {
        let path = self.path.clone();
        let expected = Arc::clone(&self.expected);
        Arc::new(move |candidate: T| {
            let exit = exit_of(&candidate);
            let verdict = inner.as_ref().map(|check| check(candidate));
            let path = path.clone();
            let expected = Arc::clone(&expected);
            Box::pin(async move {
                let allowed = match verdict {
                    Some(verdict) => verdict.await,
                    None => true,
                };
                if allowed {
                    *expected.lock() = Some(exit);
                    path.exit_changed();
                }
                allowed
            })
        })
    }

    /// Follows the published sessions for the exit changes no pre-swap check
    /// saw: a lost session, and a reconnect that landed elsewhere.
    pub(crate) fn follow(&mut self, runtime: &tokio::runtime::Handle, mut sessions: ClientWatch) {
        let path = self.path.clone();
        let expected = Arc::clone(&self.expected);
        let exit_now = sessions
            .borrow_and_update()
            .as_ref()
            .map(|bundle| *bundle.exit_id().as_bytes());
        let mut follower = SessionFollower::new(exit_now);
        self.follower = Some(runtime.spawn(async move {
            while sessions.changed().await.is_ok() {
                let exit = sessions
                    .borrow_and_update()
                    .as_ref()
                    .map(|bundle| *bundle.exit_id().as_bytes());
                if follower.moved(exit, &mut expected.lock()) {
                    path.exit_changed();
                }
            }
        }));
    }
}

impl Drop for ConsentSession {
    fn drop(&mut self) {
        if let Some(follower) = self.follower.take() {
            follower.abort();
        }
        self.path.session_down();
    }
}

/// Which session changes mean the consent path must be told of a new exit.
pub(crate) struct SessionFollower {
    last: Option<ExitKey>,
}

impl SessionFollower {
    pub(crate) fn new(current: Option<ExitKey>) -> Self {
        Self { last: current }
    }

    /// Whether the session now on `exit` is a move the path has not been told
    /// of. A lost session is one (whatever comes next may be another exit);
    /// the session that follows a loss is not a second one; a move a pre-swap
    /// check announced (`expected`) is not either.
    pub(crate) fn moved(&mut self, exit: Option<ExitKey>, expected: &mut Option<ExitKey>) -> bool {
        let moved = match exit {
            None => self.last.is_some(),
            Some(exit) if *expected == Some(exit) => {
                *expected = None;
                false
            }
            Some(exit) => self.last.is_some_and(|last| last != exit),
        };
        self.last = exit;
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: ExitKey = [1; 16];
    const B: ExitKey = [2; 16];

    #[test]
    fn a_session_follower_signals_each_move_once() {
        let mut follower = SessionFollower::new(Some(A));
        let mut expected = None;
        assert!(
            !follower.moved(Some(A), &mut expected),
            "same exit, nothing moved"
        );
        assert!(
            follower.moved(Some(B), &mut expected),
            "a reconnect elsewhere"
        );
        assert!(follower.moved(None, &mut expected), "a lost session");
        assert!(
            !follower.moved(Some(A), &mut expected),
            "the session after a loss was already announced by the loss"
        );
    }

    #[test]
    fn a_move_a_pre_swap_check_announced_is_not_announced_again() {
        let mut follower = SessionFollower::new(Some(A));
        let mut expected = Some(B);
        assert!(!follower.moved(Some(B), &mut expected));
        assert_eq!(expected, None, "consumed");
        assert!(
            follower.moved(Some(A), &mut expected),
            "a later move counts"
        );
    }

    #[tokio::test]
    async fn an_allowed_swap_ends_the_old_exits_exchanges_and_a_refused_one_does_not() {
        let session = ConsentSession::new();
        session.up(Ipv4Addr::new(10, 66, 3, 7));
        let transport = session.transport();
        let refuse: PreSwapCheckFn<u8> = Arc::new(|_| Box::pin(async { false }));
        let refusing = session.pre_swap_check(Some(refuse), |exit| [*exit; 16]);
        let allowing = session.pre_swap_check(None, |exit| [*exit; 16]);

        let mut flow = transport.open(47_001).await.expect("open");
        assert!(!refusing(2).await);
        assert!(
            flow.send(b"\x00\x01still this exit").await.is_ok(),
            "a refused swap leaves the exit, and its exchanges, alone"
        );

        assert!(allowing(2).await);
        assert!(
            flow.send(b"\x00\x01old exit").await.is_err(),
            "after an allowed swap nothing of the old exit may be sent"
        );
        assert_eq!(*session.expected.lock(), Some([2; 16]));
    }

    #[tokio::test]
    async fn dropping_the_session_refuses_every_exchange() {
        let session = ConsentSession::new();
        session.up(Ipv4Addr::new(10, 66, 3, 7));
        let transport = session.transport();
        drop(session);
        assert!(transport.open(47_001).await.is_err());
    }
}
