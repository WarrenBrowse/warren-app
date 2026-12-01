//! The exit a multi-hop tunnel carries its traffic through right now.
//!
//! A gap-free migration (ADR 36) moves the live session onto another exit
//! without rebuilding the tunnel, so the exit the tunnel was built for only
//! names where it started. The guards that act on "this tunnel's exit" (the
//! drain reactor, the egress probe migrating off a dead exit) read it here,
//! or after the first migration they would charge the exit the session
//! already left and keep the one it is on.

use std::sync::Arc;

use tokio::sync::watch;
use warrenguard_transport::bundle::MultiHopBundle;

/// The exit of the session the supervisor publishes, `None` while it
/// publishes none (between a close and the next dial).
pub(crate) type ExitInUse = Arc<dyn Fn() -> Option<[u8; 16]> + Send + Sync>;

/// A published session, as far as naming its circuit goes.
pub(crate) trait SessionExit {
    fn exit_id_bytes(&self) -> [u8; 16];

    /// The relay the session entered through, `None` when its dial did not
    /// name one.
    fn relay_id_bytes(&self) -> Option<[u8; 16]>;
}

impl SessionExit for MultiHopBundle {
    fn exit_id_bytes(&self) -> [u8; 16] {
        *self.exit_id().as_bytes()
    }

    fn relay_id_bytes(&self) -> Option<[u8; 16]> {
        self.relay_id()
    }
}

/// The circuit a published session runs on: the relay it entered through
/// and the exit it leaves by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionCircuit {
    /// The entry relay, `None` when the session's dial did not name it.
    pub relay_id: Option<[u8; 16]>,
    /// The exit.
    pub exit_id: [u8; 16],
}

/// The circuit of the session the supervisor publishes, `None` while it
/// publishes none (between a close and the next dial).
pub(crate) type CircuitInUse = Arc<dyn Fn() -> Option<SessionCircuit> + Send + Sync>;

/// Read the circuit off the sessions published on `sessions`. A cold
/// redial after a retarget moves the session onto another circuit without
/// any swap to report, so only the published session says where traffic
/// runs.
pub(crate) fn circuit_following<S>(sessions: watch::Receiver<Option<Arc<S>>>) -> CircuitInUse
where
    S: SessionExit + Send + Sync + 'static,
{
    Arc::new(move || {
        sessions.borrow().as_ref().map(|s| SessionCircuit {
            relay_id: s.relay_id_bytes(),
            exit_id: s.exit_id_bytes(),
        })
    })
}

/// Read the exit off the sessions published on `sessions`.
pub(crate) fn following<S>(sessions: watch::Receiver<Option<Arc<S>>>) -> ExitInUse
where
    S: SessionExit + Send + Sync + 'static,
{
    Arc::new(move || sessions.borrow().as_ref().map(|s| s.exit_id_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Session([u8; 16]);

    impl SessionExit for Session {
        fn exit_id_bytes(&self) -> [u8; 16] {
            self.0
        }

        fn relay_id_bytes(&self) -> Option<[u8; 16]> {
            Some([0xEE; 16])
        }
    }

    #[test]
    fn names_the_circuit_of_the_session_published_now() {
        let (publisher, sessions) = watch::channel(Some(Arc::new(Session([1; 16]))));
        let circuit = circuit_following(sessions);
        assert_eq!(
            circuit(),
            Some(SessionCircuit {
                relay_id: Some([0xEE; 16]),
                exit_id: [1; 16]
            })
        );

        publisher.send_replace(None);
        assert_eq!(circuit(), None, "no session while the supervisor redials");
    }

    #[test]
    fn names_the_exit_of_the_session_published_now() {
        let (publisher, sessions) = watch::channel(Some(Arc::new(Session([1; 16]))));
        let exit_in_use = following(sessions);
        assert_eq!(exit_in_use(), Some([1; 16]));

        publisher.send_replace(Some(Arc::new(Session([2; 16]))));
        assert_eq!(
            exit_in_use(),
            Some([2; 16]),
            "a migration swapped the session"
        );

        publisher.send_replace(None);
        assert_eq!(
            exit_in_use(),
            None,
            "no session is published while the supervisor redials"
        );
    }
}
