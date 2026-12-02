//! The flows the VPN tunnel delivered to this host, so the split tunnel never
//! sends their answers out of the physical interface.
//!
//! An excluded process whose socket listens on every address receives what
//! arrives through the tunnel too, a forwarded port above all. Its answer
//! carries the tunnel's address, like every packet the split tunnel sees, and
//! an excluded process's packets are rewritten to the physical address and
//! sent out of the physical interface: the peer would get the answer from the
//! user's real address. A packet that answers a flow the tunnel delivered is
//! dropped instead.
//!
//! The arrivals are read off a BPF device on the VPN interface that sees what
//! it receives. The kernel taps a packet there before it delivers it, so a
//! read made when the answer is about to be classified already holds the
//! packet it answers.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::{Duration, Instant},
};

const TCP: u8 = 6;
const UDP: u8 = 17;

/// How long a datagram flow is remembered after its last arrival.
const UDP_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long a TCP flow is remembered after its last arrival: an established
/// connection can stay silent for long before its listener answers.
const TCP_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
/// Flows remembered at most; the oldest goes first.
const CAPACITY: usize = 16_384;

/// One flow, from this host's side: its transport, its local port, and the
/// remote end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FlowKey {
    protocol: u8,
    local_port: u16,
    remote: IpAddr,
    remote_port: u16,
}

/// The transport, source and destination of an IP packet, when it carries
/// TCP or UDP and its headers are whole.
struct Ends {
    protocol: u8,
    source: IpAddr,
    source_port: u16,
    destination: IpAddr,
    destination_port: u16,
}

fn ends(packet: &[u8]) -> Option<Ends> {
    let version = packet.first()? >> 4;
    let (protocol, source, destination, transport) = match version {
        4 => {
            let header_len = usize::from(packet.first()? & 0x0f) * 4;
            if header_len < 20 || packet.len() < header_len {
                return None;
            }
            // A fragment past the first carries no ports.
            let fragment_offset = u16::from_be_bytes([packet[6], packet[7]]) & 0x1fff;
            if fragment_offset != 0 {
                return None;
            }
            let source: [u8; 4] = packet[12..16].try_into().ok()?;
            let destination: [u8; 4] = packet[16..20].try_into().ok()?;
            (
                packet[9],
                IpAddr::V4(Ipv4Addr::from(source)),
                IpAddr::V4(Ipv4Addr::from(destination)),
                &packet[header_len..],
            )
        }
        6 => {
            if packet.len() < 40 {
                return None;
            }
            let source: [u8; 16] = packet[8..24].try_into().ok()?;
            let destination: [u8; 16] = packet[24..40].try_into().ok()?;
            (
                packet[6],
                IpAddr::V6(Ipv6Addr::from(source)),
                IpAddr::V6(Ipv6Addr::from(destination)),
                &packet[40..],
            )
        }
        _ => return None,
    };
    if protocol != TCP && protocol != UDP || transport.len() < 4 {
        return None;
    }
    Some(Ends {
        protocol,
        source,
        source_port: u16::from_be_bytes([transport[0], transport[1]]),
        destination,
        destination_port: u16::from_be_bytes([transport[2], transport[3]]),
    })
}

/// The flows the tunnel delivered, with when each last arrived.
#[derive(Default)]
pub struct TunnelArrivals {
    flows: HashMap<FlowKey, Instant>,
}

impl TunnelArrivals {
    /// `packet` arrived through the tunnel: remember its flow when it is
    /// addressed to one of `tunnel_addresses`.
    pub fn record(&mut self, packet: &[u8], tunnel_addresses: &[IpAddr], now: Instant) {
        let Some(ends) = ends(packet) else {
            return;
        };
        if !tunnel_addresses.contains(&ends.destination) {
            return;
        }
        let key = FlowKey {
            protocol: ends.protocol,
            local_port: ends.destination_port,
            remote: ends.source,
            remote_port: ends.source_port,
        };
        if self.flows.len() >= CAPACITY && !self.flows.contains_key(&key) {
            self.forget_expired(now);
            if self.flows.len() >= CAPACITY
                && let Some(oldest) = self
                    .flows
                    .iter()
                    .min_by_key(|(_, at)| **at)
                    .map(|(key, _)| *key)
            {
                self.flows.remove(&oldest);
            }
        }
        self.flows.insert(key, now);
    }

    /// Whether `packet`, about to leave, answers a flow the tunnel delivered.
    pub fn answers(&self, packet: &[u8], now: Instant) -> bool {
        let Some(ends) = ends(packet) else {
            return false;
        };
        let key = FlowKey {
            protocol: ends.protocol,
            local_port: ends.source_port,
            remote: ends.destination,
            remote_port: ends.destination_port,
        };
        self.flows
            .get(&key)
            .is_some_and(|at| now.saturating_duration_since(*at) < timeout(key.protocol))
    }

    fn forget_expired(&mut self, now: Instant) {
        self.flows
            .retain(|key, at| now.saturating_duration_since(*at) < timeout(key.protocol));
    }
}

fn timeout(protocol: u8) -> Duration {
    if protocol == TCP {
        TCP_TIMEOUT
    } else {
        UDP_TIMEOUT
    }
}

/// The IP packet a BPF device on a utun captured: past the four-byte address
/// family the loopback link type puts first.
pub fn utun_payload(frame: &[u8]) -> Option<&[u8]> {
    frame.get(4..)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TUNNEL: Ipv4Addr = Ipv4Addr::new(10, 66, 0, 2);
    const PEER: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 7);

    fn ipv4(protocol: u8, source: (Ipv4Addr, u16), destination: (Ipv4Addr, u16)) -> Vec<u8> {
        let mut packet = vec![0u8; 28];
        packet[0] = 0x45;
        packet[9] = protocol;
        packet[12..16].copy_from_slice(&source.0.octets());
        packet[16..20].copy_from_slice(&destination.0.octets());
        packet[20..22].copy_from_slice(&source.1.to_be_bytes());
        packet[22..24].copy_from_slice(&destination.1.to_be_bytes());
        packet
    }

    fn tunnel() -> Vec<IpAddr> {
        vec![IpAddr::V4(TUNNEL)]
    }

    #[test]
    fn the_answer_to_a_datagram_the_tunnel_delivered_is_recognised() {
        let now = Instant::now();
        let mut arrivals = TunnelArrivals::default();
        arrivals.record(&ipv4(UDP, (PEER, 53793), (TUNNEL, 47001)), &tunnel(), now);

        assert!(arrivals.answers(&ipv4(UDP, (TUNNEL, 47001), (PEER, 53793)), now));
    }

    #[test]
    fn an_excluded_process_s_own_flows_are_not_answers() {
        let now = Instant::now();
        let mut arrivals = TunnelArrivals::default();
        arrivals.record(&ipv4(UDP, (PEER, 53793), (TUNNEL, 47001)), &tunnel(), now);

        assert!(!arrivals.answers(&ipv4(UDP, (TUNNEL, 47002), (PEER, 53793)), now));
        assert!(!arrivals.answers(&ipv4(UDP, (TUNNEL, 47001), (PEER, 443)), now));
        assert!(!arrivals.answers(&ipv4(TCP, (TUNNEL, 47001), (PEER, 53793)), now));
    }

    #[test]
    fn a_connection_the_tunnel_delivered_is_recognised_in_tcp_too() {
        let now = Instant::now();
        let mut arrivals = TunnelArrivals::default();
        arrivals.record(&ipv4(TCP, (PEER, 40000), (TUNNEL, 8080)), &tunnel(), now);

        assert!(arrivals.answers(&ipv4(TCP, (TUNNEL, 8080), (PEER, 40000)), now));
    }

    #[test]
    fn only_arrivals_for_the_tunnel_address_count() {
        let now = Instant::now();
        let mut arrivals = TunnelArrivals::default();
        let other = Ipv4Addr::new(10, 66, 0, 9);
        arrivals.record(&ipv4(UDP, (PEER, 53793), (other, 47001)), &tunnel(), now);

        assert!(!arrivals.answers(&ipv4(UDP, (TUNNEL, 47001), (PEER, 53793)), now));
    }

    #[test]
    fn a_datagram_flow_is_forgotten_after_its_timeout() {
        let now = Instant::now();
        let mut arrivals = TunnelArrivals::default();
        arrivals.record(&ipv4(UDP, (PEER, 53793), (TUNNEL, 47001)), &tunnel(), now);

        let later = now + UDP_TIMEOUT;
        assert!(!arrivals.answers(&ipv4(UDP, (TUNNEL, 47001), (PEER, 53793)), later));
    }

    #[test]
    fn a_utun_capture_is_read_past_its_family_header() {
        let packet = ipv4(UDP, (PEER, 1), (TUNNEL, 2));
        let mut frame = vec![0, 0, 0, 2];
        frame.extend_from_slice(&packet);

        assert_eq!(utun_payload(&frame), Some(&packet[..]));
    }
}
