//! Admission of a local client session's flow beside the system tunnel.
//!
//! A local Warren SDK client (an unprivileged proxy, the extension's helper)
//! asks the daemon for a pass for the one flow it is about to open to a Warren
//! listener. This module decides whether to grant it; it knows nothing of the
//! firewall that will enforce it. Design: `docs/local-client-sessions.md`,
//! section 4; an optional feature, off by default, that nothing calls yet.

use std::net::SocketAddr;

use super::{Endpoint, TransportProtocol};

/// Live grants one caller may hold: a wallet holds 5 sessions at once, so a
/// sixth pass would have no session to carry.
pub const MAX_GRANTS_PER_CALLER: usize = 5;

/// What a local client asks for: the socket it already bound, and where it
/// will send from it. The transport is not the client's to choose: the grant
/// takes the app's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClientRequest {
    /// The source port of the client's bound socket.
    pub local_port: u16,
    /// The Warren listener it will dial.
    pub destination: SocketAddr,
}

/// What the app shows of itself right now, which a grant may not undo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppPosture {
    /// The transport of the app's own carrier: UDP for QUIC, TCP for the
    /// `:443/tcp` fallback when UDP is filtered.
    pub carrier: TransportProtocol,
    /// The owner expects zero packets outside the tunnel.
    pub lockdown: bool,
    /// The app reaches its exit through an entry: the ISP sees the entry
    /// alone.
    pub multihop: bool,
}

/// A pass for one flow: one caller's one source port to one Warren listener.
///
/// `C` is the caller's identity as the operating system reported it on the
/// management connection (a uid on Unix), never a value the request carried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalClientGrant<C> {
    /// Who may send the flow.
    pub caller: C,
    /// From which source port.
    pub local_port: u16,
    /// To which listener, on the app's transport.
    pub relay: Endpoint,
}

/// Why a request was not granted. The client then nests, as it does without
/// the feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LocalClientRefusal {
    /// The owner chose lockdown: nothing leaves outside the tunnel.
    #[error("lockdown is on: nothing leaves outside the tunnel")]
    Lockdown,
    /// The app runs multihop: a direct flow would show a node the owner
    /// reaches only through its entry.
    #[error("the app runs multihop: a direct flow would show a node it hides")]
    Multihop,
    /// The caller already holds [`MAX_GRANTS_PER_CALLER`] live grants.
    #[error("the caller already holds its maximum of live grants")]
    TooManyGrants,
    /// Port 0 names no socket, so the pass could not be scoped to one flow.
    #[error("the request names no bound socket (local port 0)")]
    UnboundPort,
    /// The destination is not a listener the daemon verified on the app's
    /// transport: a pass there would make the kill switch a general bypass.
    #[error("the destination is not a verified Warren listener on the app's transport")]
    NotAWarrenListener,
}

/// Grants `request` to `caller`, who already holds `live` grants, when the
/// app's `posture` allows a flow beside it at all, the request names a bound
/// socket, and its destination is among `verified`, the relay endpoints the
/// daemon itself verified, on the app's own transport.
pub fn admit<C>(
    caller: C,
    request: LocalClientRequest,
    verified: &[Endpoint],
    posture: AppPosture,
    live: usize,
) -> Result<LocalClientGrant<C>, LocalClientRefusal> {
    if posture.lockdown {
        return Err(LocalClientRefusal::Lockdown);
    }
    if posture.multihop {
        return Err(LocalClientRefusal::Multihop);
    }
    if live >= MAX_GRANTS_PER_CALLER {
        return Err(LocalClientRefusal::TooManyGrants);
    }
    if request.local_port == 0 {
        return Err(LocalClientRefusal::UnboundPort);
    }
    let relay = Endpoint::from_socket_address(request.destination, posture.carrier);
    if !verified.contains(&relay) {
        return Err(LocalClientRefusal::NotAWarrenListener);
    }
    Ok(LocalClientGrant {
        caller,
        local_port: request.local_port,
        relay,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: u32 = 501;

    fn relay(protocol: TransportProtocol) -> Endpoint {
        Endpoint::from_socket_address("198.51.100.7:443".parse().unwrap(), protocol)
    }

    fn verified() -> Vec<Endpoint> {
        vec![
            relay(TransportProtocol::Udp),
            relay(TransportProtocol::Tcp),
            Endpoint::from_socket_address(
                "[2001:db8::9]:443".parse().unwrap(),
                TransportProtocol::Udp,
            ),
        ]
    }

    /// The app connected on QUIC, single hop, no lockdown, no grant yet.
    fn open_posture() -> AppPosture {
        AppPosture {
            carrier: TransportProtocol::Udp,
            lockdown: false,
            multihop: false,
        }
    }

    fn request(destination: &str) -> LocalClientRequest {
        LocalClientRequest {
            local_port: 50_123,
            destination: destination.parse().unwrap(),
        }
    }

    fn admit_one(
        request: LocalClientRequest,
        posture: AppPosture,
    ) -> Result<LocalClientGrant<u32>, LocalClientRefusal> {
        admit(OWNER, request, &verified(), posture, 0)
    }

    #[test]
    fn a_bound_socket_to_a_verified_listener_is_granted_on_the_apps_carrier() {
        assert_eq!(
            admit_one(request("198.51.100.7:443"), open_posture()),
            Ok(LocalClientGrant {
                caller: OWNER,
                local_port: 50_123,
                relay: relay(TransportProtocol::Udp),
            })
        );
    }

    /// The app fell back to TLS over TCP because UDP is filtered: a QUIC flow
    /// beside it would show what the app hides.
    #[test]
    fn the_grant_carries_the_transport_the_app_uses_now() {
        let tcp = AppPosture {
            carrier: TransportProtocol::Tcp,
            ..open_posture()
        };
        assert_eq!(
            admit_one(request("198.51.100.7:443"), tcp).map(|g| g.relay),
            Ok(relay(TransportProtocol::Tcp))
        );
    }

    #[test]
    fn an_ipv6_listener_is_granted_like_an_ipv4_one() {
        assert!(admit_one(request("[2001:db8::9]:443"), open_posture()).is_ok());
    }

    #[test]
    fn a_destination_that_is_no_warren_listener_is_refused() {
        assert_eq!(
            admit_one(request("192.0.2.1:443"), open_posture()),
            Err(LocalClientRefusal::NotAWarrenListener),
            "a pass to an arbitrary host would make the kill switch a bypass"
        );
        assert_eq!(
            admit_one(request("198.51.100.7:22"), open_posture()),
            Err(LocalClientRefusal::NotAWarrenListener)
        );
    }

    #[test]
    fn a_listener_verified_on_another_transport_than_the_apps_is_refused() {
        let v6_udp_only = AppPosture {
            carrier: TransportProtocol::Tcp,
            ..open_posture()
        };
        assert_eq!(
            admit_one(request("[2001:db8::9]:443"), v6_udp_only),
            Err(LocalClientRefusal::NotAWarrenListener)
        );
    }

    #[test]
    fn a_request_naming_no_bound_socket_is_refused() {
        let unbound = LocalClientRequest {
            local_port: 0,
            ..request("198.51.100.7:443")
        };
        assert_eq!(
            admit_one(unbound, open_posture()),
            Err(LocalClientRefusal::UnboundPort),
            "port 0 would scope the pass to every socket of the account"
        );
    }

    /// The owner of a lockdown expects zero packets outside the tunnel.
    #[test]
    fn nothing_is_granted_in_lockdown() {
        let lockdown = AppPosture {
            lockdown: true,
            ..open_posture()
        };
        assert_eq!(
            admit_one(request("198.51.100.7:443"), lockdown),
            Err(LocalClientRefusal::Lockdown)
        );
    }

    /// In multihop the ISP sees the entry alone; a direct flow to another
    /// verified relay would show a node the owner reaches only through it.
    #[test]
    fn nothing_is_granted_while_the_app_runs_multihop() {
        let multihop = AppPosture {
            multihop: true,
            ..open_posture()
        };
        assert_eq!(
            admit_one(request("198.51.100.7:443"), multihop),
            Err(LocalClientRefusal::Multihop)
        );
    }

    /// A wallet holds 5 sessions at once: a sixth pass has no session to
    /// carry.
    #[test]
    fn a_caller_holds_at_most_five_live_grants() {
        let r = request("198.51.100.7:443");
        assert!(
            admit(
                OWNER,
                r,
                &verified(),
                open_posture(),
                MAX_GRANTS_PER_CALLER - 1
            )
            .is_ok()
        );
        assert_eq!(
            admit(OWNER, r, &verified(), open_posture(), MAX_GRANTS_PER_CALLER),
            Err(LocalClientRefusal::TooManyGrants)
        );
        assert_eq!(MAX_GRANTS_PER_CALLER, 5);
    }
}
