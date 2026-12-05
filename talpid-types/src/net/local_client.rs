//! Admission of a local client session's flow beside the system tunnel.
//!
//! A local Warren SDK client (an unprivileged proxy, the extension's helper)
//! asks the daemon for a pass for the one flow it is about to open to a Warren
//! listener. This module decides whether to grant it; it knows nothing of the
//! firewall that will enforce it. Design: `docs/local-client-sessions.md`.

use std::net::SocketAddr;

use super::{Endpoint, TransportProtocol};

/// What a local client asks for: the socket it already bound, and where it
/// will send from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClientRequest {
    /// The source port of the client's bound socket.
    pub local_port: u16,
    /// The Warren listener it will dial.
    pub destination: SocketAddr,
    /// The transport of that dial.
    pub protocol: TransportProtocol,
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
    /// To which listener, on which transport.
    pub relay: Endpoint,
}

/// Why a request was not granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LocalClientRefusal {
    /// Port 0 names no socket, so the pass could not be scoped to one flow.
    #[error("the request names no bound socket (local port 0)")]
    UnboundPort,
    /// The destination is not a listener of a node the daemon verified: a
    /// pass there would make the kill switch a general bypass.
    #[error("the destination is not a verified Warren listener")]
    NotAWarrenListener,
}

/// Grants `request` to `caller` when it names a bound socket and a listener
/// among `verified`, the relay endpoints the daemon itself verified.
pub fn admit<C>(
    caller: C,
    request: LocalClientRequest,
    verified: &[Endpoint],
) -> Result<LocalClientGrant<C>, LocalClientRefusal> {
    if request.local_port == 0 {
        return Err(LocalClientRefusal::UnboundPort);
    }
    let relay = Endpoint::from_socket_address(request.destination, request.protocol);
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

    fn relay_udp() -> Endpoint {
        Endpoint::from_socket_address("198.51.100.7:443".parse().unwrap(), TransportProtocol::Udp)
    }

    fn verified() -> Vec<Endpoint> {
        vec![
            relay_udp(),
            Endpoint::from_socket_address(
                "203.0.113.9:443".parse().unwrap(),
                TransportProtocol::Tcp,
            ),
        ]
    }

    fn request(destination: &str, protocol: TransportProtocol) -> LocalClientRequest {
        LocalClientRequest {
            local_port: 50_123,
            destination: destination.parse().unwrap(),
            protocol,
        }
    }

    #[test]
    fn a_bound_socket_to_a_verified_listener_is_granted_to_the_caller() {
        let grant = admit(
            OWNER,
            request("198.51.100.7:443", TransportProtocol::Udp),
            &verified(),
        );
        assert_eq!(
            grant,
            Ok(LocalClientGrant {
                caller: OWNER,
                local_port: 50_123,
                relay: relay_udp(),
            })
        );
    }

    #[test]
    fn a_destination_that_is_no_warren_listener_is_refused() {
        assert_eq!(
            admit(
                OWNER,
                request("192.0.2.1:443", TransportProtocol::Udp),
                &verified()
            ),
            Err(LocalClientRefusal::NotAWarrenListener),
            "a pass to an arbitrary host would make the kill switch a bypass"
        );
    }

    #[test]
    fn a_verified_address_on_another_port_is_refused() {
        assert_eq!(
            admit(
                OWNER,
                request("198.51.100.7:22", TransportProtocol::Udp),
                &verified()
            ),
            Err(LocalClientRefusal::NotAWarrenListener)
        );
    }

    #[test]
    fn a_verified_address_on_a_transport_it_does_not_listen_on_is_refused() {
        assert_eq!(
            admit(
                OWNER,
                request("198.51.100.7:443", TransportProtocol::Tcp),
                &verified()
            ),
            Err(LocalClientRefusal::NotAWarrenListener)
        );
    }

    #[test]
    fn a_request_naming_no_bound_socket_is_refused() {
        let unbound = LocalClientRequest {
            local_port: 0,
            ..request("198.51.100.7:443", TransportProtocol::Udp)
        };
        assert_eq!(
            admit(OWNER, unbound, &verified()),
            Err(LocalClientRefusal::UnboundPort),
            "port 0 would scope the pass to every socket of the account"
        );
    }
}
