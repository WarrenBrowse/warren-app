//! Re-reading the signed exit list while the tunnel the user wants is down.
//!
//! An exit that dies without a drain answers nothing: no refusal asks for the
//! list, and the daemon re-reads it hourly otherwise. The API marks the exit
//! stale 61 to 91 s after it falls silent, and the mark is what moves a pinned
//! client off it (failed dials alone never do). So while the user wants a
//! tunnel and none is up, the list is read [`FIRST_READ`] after the outage
//! began, then every [`READ_EVERY`] for [`QUICK_READS`] reads, then every
//! [`READ_EVERY_LATER`].

use std::time::Duration;

use talpid_types::tunnel::TunnelStateTransition;

/// The first read after the tunnel went down. The session-loss guard leaves
/// Connected 15 s after the exit went silent, so this lands about 30 s after.
pub const FIRST_READ: Duration = Duration::from_secs(15);
/// The cadence while the stale mark may still be coming.
pub const READ_EVERY: Duration = Duration::from_secs(30);
/// Reads at [`READ_EVERY`] before the cadence slows.
pub const QUICK_READS: u32 = 10;
/// The cadence of a long outage.
pub const READ_EVERY_LATER: Duration = Duration::from_secs(120);

/// How long to wait before the read numbered `read` (0 for the first) of one
/// outage.
pub fn delay_before(read: u32) -> Duration {
    match read {
        0 => FIRST_READ,
        n if n <= QUICK_READS => READ_EVERY,
        _ => READ_EVERY_LATER,
    }
}

/// What a tunnel state does to the reads of an outage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// An outage began: start reading.
    Start,
    /// Keep what runs, if anything.
    Keep,
    /// The tunnel is up, or no longer wanted: stop.
    Stop,
}

/// What entering `next` does, given whether the user wants a tunnel and
/// whether reads already run.
pub fn on_transition(secured: bool, next: &TunnelStateTransition, running: bool) -> Reads {
    match next {
        _ if !secured => Reads::Stop,
        TunnelStateTransition::Connected(_)
        | TunnelStateTransition::Disconnected { .. }
        | TunnelStateTransition::Disconnecting(_) => Reads::Stop,
        TunnelStateTransition::Connecting(_) | TunnelStateTransition::Error(_) if !running => {
            Reads::Start
        }
        _ => Reads::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talpid_types::tunnel::ErrorStateCause;

    fn connecting() -> TunnelStateTransition {
        TunnelStateTransition::Connecting(talpid_types::net::TunnelEndpoint {
            endpoint: talpid_types::net::Endpoint::new(
                std::net::Ipv4Addr::new(198, 51, 100, 9),
                443,
                talpid_types::net::TransportProtocol::Udp,
            ),
            quantum_resistant: false,
            entry_endpoint: None,
            tunnel_interface: None,
            daita: false,
            effective_mtu: None,
            legs_bonded: 0,
            legs_not_delivering: 0,
            tunnel_type: talpid_types::net::TunnelType::Warren,
        })
    }

    #[test]
    fn a_tunnel_the_user_wants_and_does_not_have_starts_the_reads_once() {
        assert_eq!(on_transition(true, &connecting(), false), Reads::Start);
        assert_eq!(on_transition(true, &connecting(), true), Reads::Keep);
        let error = TunnelStateTransition::Error(talpid_types::tunnel::ErrorState::new(
            ErrorStateCause::StartTunnelError,
            None,
        ));
        assert_eq!(on_transition(true, &error, true), Reads::Keep);
        assert_eq!(on_transition(true, &error, false), Reads::Start);
    }

    #[test]
    fn a_tunnel_up_or_no_longer_wanted_stops_them() {
        let connected = match connecting() {
            TunnelStateTransition::Connecting(endpoint) => {
                TunnelStateTransition::Connected(endpoint)
            }
            _ => unreachable!(),
        };
        assert_eq!(on_transition(true, &connected, true), Reads::Stop);
        assert_eq!(
            on_transition(
                true,
                &TunnelStateTransition::Disconnected { locked_down: false },
                true
            ),
            Reads::Stop
        );
        // The user disconnected: a read would tell the API which country the
        // pin names, from the user's own address.
        assert_eq!(on_transition(false, &connecting(), true), Reads::Stop);
    }

    #[test]
    fn the_list_is_read_about_30_s_into_an_outage_then_every_30_s_then_slower() {
        let at: Vec<u64> = (0..13)
            .scan(Duration::ZERO, |t, read| {
                *t += delay_before(read);
                Some(t.as_secs())
            })
            .collect();
        assert_eq!(
            at,
            vec![15, 45, 75, 105, 135, 165, 195, 225, 255, 285, 315, 435, 555]
        );
    }
}
