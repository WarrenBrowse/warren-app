//! The forwarded ports, so the split tunnel never sends an excluded answer to
//! one out of the physical interface.
//!
//! Inbound traffic nobody asked for reaches a client only on a forwarded
//! port. An excluded process whose socket listens on every address receives
//! it through the tunnel, and its answer carries the tunnel's address, like
//! every packet the split tunnel sees: an excluded process's packets are
//! rewritten to the physical address and sent out of the physical interface,
//! so the peer would get the answer from the user's real address. An excluded
//! packet from the tunnel address whose source port is a forwarded internal
//! port is dropped instead, and so is an excluded fragment that cannot be
//! tied to a port.
//!
//! The set is the daemon's, written when the port-forward rules change. A
//! port taken out of it stays for the longest lifetime an exit grants a
//! mapping, which is how long the exit may still forward to it.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{OnceLock, RwLock},
    time::{Duration, Instant},
};

use talpid_types::net::TransportProtocol;

const TCP: u8 = 6;
const UDP: u8 = 17;
const IPV6_HOP_BY_HOP: u8 = 0;
const IPV6_ROUTING: u8 = 43;
const IPV6_FRAGMENT: u8 = 44;
const IPV6_DESTINATION_OPTIONS: u8 = 60;

/// The longest lifetime an exit grants a mapping: a port taken out of the set
/// may still be forwarded to for that long.
pub const MAPPING_LIFETIME_MAX: Duration = Duration::from_secs(3600);

/// The internal ports of the port-forward rules, by transport.
#[derive(Debug, Default)]
pub struct ForwardedPorts {
    active: HashSet<(u8, u16)>,
    lingering: HashMap<(u8, u16), Instant>,
}

fn protocol_number(protocol: TransportProtocol) -> u8 {
    match protocol {
        TransportProtocol::Udp => UDP,
        TransportProtocol::Tcp => TCP,
    }
}

impl ForwardedPorts {
    /// Replace the set with `ports`. A port no longer in it is kept until
    /// `linger` has passed, since its mapping may outlive the rule.
    pub fn set(&mut self, ports: &[(TransportProtocol, u16)], linger: Duration, now: Instant) {
        let next: HashSet<(u8, u16)> = ports
            .iter()
            .filter(|(_, port)| *port != 0)
            .map(|(protocol, port)| (protocol_number(*protocol), *port))
            .collect();
        for gone in self.active.difference(&next) {
            self.lingering.insert(*gone, now + linger);
        }
        for kept in &next {
            self.lingering.remove(kept);
        }
        self.lingering.retain(|_, until| *until > now);
        self.active = next;
    }

    fn contains(&self, protocol: u8, port: u16, now: Instant) -> bool {
        self.active.contains(&(protocol, port))
            || self
                .lingering
                .get(&(protocol, port))
                .is_some_and(|until| *until > now)
    }
}

/// What an excluded packet carries that decides it: its source, and its
/// transport and source port when it can be tied to one.
enum Origin {
    Port {
        source: IpAddr,
        protocol: u8,
        port: u16,
    },
    /// A fragment past the first, or an IPv6 fragment: no port to tie it to.
    Fragment { source: IpAddr },
    /// Another transport (ICMP), which no rule forwards.
    Other,
}

fn origin(packet: &[u8]) -> Option<Origin> {
    match packet.first()? >> 4 {
        4 => {
            let header_len = usize::from(packet.first()? & 0x0f) * 4;
            if header_len < 20 || packet.len() < header_len {
                return None;
            }
            let source: [u8; 4] = packet[12..16].try_into().ok()?;
            let source = IpAddr::V4(Ipv4Addr::from(source));
            if u16::from_be_bytes([packet[6], packet[7]]) & 0x1fff != 0 {
                return Some(Origin::Fragment { source });
            }
            transport(source, packet[9], &packet[header_len..])
        }
        6 => {
            if packet.len() < 40 {
                return None;
            }
            let source: [u8; 16] = packet[8..24].try_into().ok()?;
            let source = IpAddr::V6(Ipv6Addr::from(source));
            let mut next = packet[6];
            let mut rest = &packet[40..];
            loop {
                match next {
                    IPV6_FRAGMENT => return Some(Origin::Fragment { source }),
                    IPV6_HOP_BY_HOP | IPV6_ROUTING | IPV6_DESTINATION_OPTIONS => {
                        if rest.len() < 2 {
                            // A chain cut short ties the packet to nothing.
                            return Some(Origin::Fragment { source });
                        }
                        let len = (usize::from(rest[1]) + 1) * 8;
                        if rest.len() < len {
                            return Some(Origin::Fragment { source });
                        }
                        next = rest[0];
                        rest = &rest[len..];
                    }
                    protocol => return transport(source, protocol, rest),
                }
            }
        }
        _ => None,
    }
}

fn transport(source: IpAddr, protocol: u8, header: &[u8]) -> Option<Origin> {
    if protocol != TCP && protocol != UDP {
        return Some(Origin::Other);
    }
    if header.len() < 2 {
        return Some(Origin::Fragment { source });
    }
    Some(Origin::Port {
        source,
        protocol,
        port: u16::from_be_bytes([header[0], header[1]]),
    })
}

/// Whether an excluded process's `packet` must not leave the physical
/// interface: it carries one of `tunnel_addresses` and either answers from a
/// forwarded port, or is a fragment that cannot be tied to a port.
pub fn excluded_packet_must_not_leave(
    packet: &[u8],
    tunnel_addresses: &[IpAddr],
    forwarded: &ForwardedPorts,
    now: Instant,
) -> bool {
    match origin(packet) {
        Some(Origin::Port {
            source,
            protocol,
            port,
        }) => tunnel_addresses.contains(&source) && forwarded.contains(protocol, port, now),
        Some(Origin::Fragment { source }) => tunnel_addresses.contains(&source),
        Some(Origin::Other) | None => false,
    }
}

fn shared() -> &'static RwLock<ForwardedPorts> {
    static FORWARDED: OnceLock<RwLock<ForwardedPorts>> = OnceLock::new();
    FORWARDED.get_or_init(RwLock::default)
}

/// The daemon's port-forward rules changed: `ports` are the internal ports
/// they forward to now.
pub fn set_forwarded_ports(ports: &[(TransportProtocol, u16)]) {
    shared()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .set(ports, MAPPING_LIFETIME_MAX, Instant::now());
}

/// [`excluded_packet_must_not_leave`] against the daemon's current set.
pub(super) fn must_not_leave(packet: &[u8], tunnel_addresses: &[IpAddr]) -> bool {
    let forwarded = shared()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    excluded_packet_must_not_leave(packet, tunnel_addresses, &forwarded, Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TUNNEL: Ipv4Addr = Ipv4Addr::new(10, 66, 0, 2);
    const PHYSICAL: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);
    const PEER: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 7);
    const TUNNEL_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2);
    const FORWARDED: u16 = 47001;

    fn ipv4(protocol: u8, source: Ipv4Addr, source_port: u16, fragment_offset: u16) -> Vec<u8> {
        let mut packet = vec![0u8; 28];
        packet[0] = 0x45;
        packet[6..8].copy_from_slice(&fragment_offset.to_be_bytes());
        packet[9] = protocol;
        packet[12..16].copy_from_slice(&source.octets());
        packet[16..20].copy_from_slice(&PEER.octets());
        packet[20..22].copy_from_slice(&source_port.to_be_bytes());
        packet[22..24].copy_from_slice(&53793u16.to_be_bytes());
        packet
    }

    fn ipv6(next_headers: &[u8], protocol: u8, source_port: u16) -> Vec<u8> {
        let mut packet = vec![0u8; 40];
        packet[0] = 0x60;
        packet[6] = *next_headers.first().unwrap_or(&protocol);
        packet[8..24].copy_from_slice(&TUNNEL_V6.octets());
        for (i, _) in next_headers.iter().enumerate() {
            let following = next_headers.get(i + 1).copied().unwrap_or(protocol);
            packet.extend_from_slice(&[following, 0, 0, 0, 0, 0, 0, 0]);
        }
        packet.extend_from_slice(&source_port.to_be_bytes());
        packet.extend_from_slice(&[0, 80, 0, 0, 0, 0]);
        packet
    }

    fn tunnel() -> Vec<IpAddr> {
        vec![IpAddr::V4(TUNNEL), IpAddr::V6(TUNNEL_V6)]
    }

    fn forwarded(now: Instant) -> ForwardedPorts {
        let mut ports = ForwardedPorts::default();
        ports.set(
            &[(TransportProtocol::Udp, FORWARDED)],
            MAPPING_LIFETIME_MAX,
            now,
        );
        ports
    }

    fn must_not_leave(packet: &[u8], ports: &ForwardedPorts, now: Instant) -> bool {
        excluded_packet_must_not_leave(packet, &tunnel(), ports, now)
    }

    #[test]
    fn an_answer_from_a_forwarded_port_with_the_tunnel_source_does_not_leave() {
        let now = Instant::now();
        let ports = forwarded(now);

        assert!(must_not_leave(
            &ipv4(UDP, TUNNEL, FORWARDED, 0),
            &ports,
            now
        ));
    }

    #[test]
    fn an_excluded_flow_from_another_port_leaves() {
        let now = Instant::now();
        let ports = forwarded(now);

        assert!(!must_not_leave(&ipv4(UDP, TUNNEL, 47002, 0), &ports, now));
        assert!(
            !must_not_leave(&ipv4(TCP, TUNNEL, FORWARDED, 0), &ports, now),
            "the rule forwards UDP only"
        );
    }

    #[test]
    fn a_fragment_past_the_first_with_the_tunnel_source_does_not_leave() {
        let now = Instant::now();
        let ports = forwarded(now);

        assert!(must_not_leave(&ipv4(UDP, TUNNEL, 47002, 185), &ports, now));
    }

    #[test]
    fn an_ipv6_fragment_with_the_tunnel_source_does_not_leave() {
        let now = Instant::now();
        let ports = forwarded(now);

        assert!(must_not_leave(
            &ipv6(&[IPV6_FRAGMENT], UDP, 47002),
            &ports,
            now
        ));
    }

    #[test]
    fn an_ipv6_answer_behind_extension_headers_is_tied_to_its_port() {
        let now = Instant::now();
        let ports = forwarded(now);

        assert!(must_not_leave(
            &ipv6(&[IPV6_HOP_BY_HOP, IPV6_DESTINATION_OPTIONS], UDP, FORWARDED),
            &ports,
            now
        ));
        assert!(!must_not_leave(
            &ipv6(&[IPV6_HOP_BY_HOP], UDP, 47002),
            &ports,
            now
        ));
    }

    #[test]
    fn a_packet_with_the_physical_source_leaves() {
        let now = Instant::now();
        let ports = forwarded(now);

        assert!(!must_not_leave(
            &ipv4(UDP, PHYSICAL, FORWARDED, 0),
            &ports,
            now
        ));
        assert!(!must_not_leave(
            &ipv4(UDP, PHYSICAL, 47002, 185),
            &ports,
            now
        ));
    }

    #[test]
    fn a_removed_rule_keeps_its_port_for_a_mapping_lifetime() {
        let now = Instant::now();
        let mut ports = forwarded(now);
        ports.set(&[], MAPPING_LIFETIME_MAX, now);

        let answer = ipv4(UDP, TUNNEL, FORWARDED, 0);
        assert!(must_not_leave(
            &answer,
            &ports,
            now + Duration::from_secs(60)
        ));
        assert!(!must_not_leave(&answer, &ports, now + MAPPING_LIFETIME_MAX));
    }
}
