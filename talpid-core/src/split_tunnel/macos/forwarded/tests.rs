use super::*;

const TUNNEL: Ipv4Addr = Ipv4Addr::new(10, 66, 0, 2);
const PHYSICAL: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 20);
const PEER: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 7);
const TUNNEL_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 2);
const PEER_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 7);
const FORWARDED: u16 = 47001;
const OTHER: u16 = 47002;

/// An IPv4 packet: `protocol` from `source:source_port`, with the fragment
/// fields `id`, `more` and `offset` (in 8-byte units).
fn ipv4(
    protocol: u8,
    source: Ipv4Addr,
    source_port: u16,
    (id, more, offset): (u16, bool, u16),
) -> Vec<u8> {
    let mut packet = vec![0u8; 28];
    packet[0] = 0x45;
    packet[4..6].copy_from_slice(&id.to_be_bytes());
    let flags_offset = offset | if more { 0x2000 } else { 0 };
    packet[6..8].copy_from_slice(&flags_offset.to_be_bytes());
    packet[9] = protocol;
    packet[12..16].copy_from_slice(&source.octets());
    packet[16..20].copy_from_slice(&PEER.octets());
    packet[20..22].copy_from_slice(&source_port.to_be_bytes());
    packet[22..24].copy_from_slice(&53793u16.to_be_bytes());
    packet
}

const WHOLE: (u16, bool, u16) = (0, false, 0);

/// The three IPv4 fragments of a 3 000-byte UDP datagram from `source_port`.
fn fragmented_ipv4(source_port: u16, id: u16) -> [Vec<u8>; 3] {
    [
        ipv4(UDP, TUNNEL, source_port, (id, true, 0)),
        ipv4(UDP, TUNNEL, source_port, (id, true, 185)),
        ipv4(UDP, TUNNEL, source_port, (id, false, 370)),
    ]
}

fn icmp(source: Ipv4Addr, kind: u8) -> Vec<u8> {
    let mut packet = ipv4(ICMP, source, 0, WHOLE);
    packet[20] = kind;
    packet[21] = 0;
    packet
}

/// An IPv6 packet behind `next_headers` (each eight bytes long), ending in
/// `protocol` whose first two bytes are `first`.
fn ipv6(
    next_headers: &[u8],
    protocol: u8,
    first: [u8; 2],
    fragment: Option<(u32, u16, bool)>,
) -> Vec<u8> {
    let mut packet = vec![0u8; 40];
    packet[0] = 0x60;
    packet[6] = *next_headers.first().unwrap_or(&protocol);
    packet[8..24].copy_from_slice(&TUNNEL_V6.octets());
    packet[24..40].copy_from_slice(&PEER_V6.octets());
    for (i, header) in next_headers.iter().enumerate() {
        let following = next_headers.get(i + 1).copied().unwrap_or(protocol);
        let mut extension = [following, 0, 0, 0, 0, 0, 0, 0];
        if *header == IPV6_FRAGMENT
            && let Some((id, offset, more)) = fragment
        {
            let offset_flags = (offset << 3) | u16::from(more);
            extension[2..4].copy_from_slice(&offset_flags.to_be_bytes());
            extension[4..8].copy_from_slice(&id.to_be_bytes());
        }
        packet.extend_from_slice(&extension);
    }
    packet.extend_from_slice(&first);
    packet.extend_from_slice(&[0, 80, 0, 0, 0, 0]);
    packet
}

fn egress() -> ExcludedEgress {
    ExcludedEgress::new(vec![IpAddr::V4(TUNNEL), IpAddr::V6(TUNNEL_V6)])
}

fn forwarded(now: Instant) -> ForwardedPorts {
    let mut ports = ForwardedPorts::default();
    ports.set_configured(
        &[(TransportProtocol::Udp, FORWARDED)],
        MAPPING_LIFETIME_MAX,
        now,
    );
    ports
}

#[test]
fn an_answer_from_a_forwarded_port_with_the_tunnel_source_does_not_leave() {
    let now = Instant::now();
    let ports = forwarded(now);

    assert!(egress().must_not_leave(&ipv4(UDP, TUNNEL, FORWARDED, WHOLE), &ports, now));
}

#[test]
fn an_excluded_flow_from_another_port_leaves() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();

    assert!(!egress.must_not_leave(&ipv4(UDP, TUNNEL, OTHER, WHOLE), &ports, now));
    assert!(
        !egress.must_not_leave(&ipv4(TCP, TUNNEL, FORWARDED, WHOLE), &ports, now),
        "the rule forwards UDP only"
    );
}

#[test]
fn a_packet_with_the_physical_source_leaves() {
    let now = Instant::now();
    let ports = forwarded(now);

    assert!(!egress().must_not_leave(&ipv4(UDP, PHYSICAL, FORWARDED, WHOLE), &ports, now));
}

#[test]
fn a_large_answer_from_a_forwarded_port_loses_every_fragment() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();

    for fragment in fragmented_ipv4(FORWARDED, 7) {
        assert!(egress.must_not_leave(&fragment, &ports, now));
    }
}

#[test]
fn a_large_excluded_datagram_from_another_port_is_delivered_whole() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();
    // A dropped datagram of its own on the same ends, so only the
    // identification tells the two apart.
    for fragment in fragmented_ipv4(FORWARDED, 7) {
        egress.must_not_leave(&fragment, &ports, now);
    }

    for fragment in fragmented_ipv4(OTHER, 8) {
        assert!(!egress.must_not_leave(&fragment, &ports, now));
    }
}

#[test]
fn with_no_rule_no_fragment_is_dropped() {
    let now = Instant::now();
    let ports = ForwardedPorts::default();
    let mut egress = egress();

    for fragment in fragmented_ipv4(FORWARDED, 7) {
        assert!(!egress.must_not_leave(&fragment, &ports, now));
    }
}

#[test]
fn a_full_fragment_table_drops_later_tunnel_fragments_until_it_lapses() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();
    for id in 0..=u16::try_from(FRAGMENT_CAPACITY).unwrap() {
        egress.must_not_leave(&ipv4(UDP, TUNNEL, FORWARDED, (id, true, 0)), &ports, now);
    }

    let unrelated_later = ipv4(UDP, TUNNEL, OTHER, (60_000, false, 185));
    assert!(egress.must_not_leave(&unrelated_later, &ports, now));
    assert!(!egress.must_not_leave(&unrelated_later, &ports, now + FRAGMENT_MEMORY));
}

#[test]
fn an_ipv6_answer_from_a_forwarded_port_loses_every_fragment() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();
    let port = FORWARDED.to_be_bytes();

    let first = ipv6(&[IPV6_FRAGMENT], UDP, port, Some((9, 0, true)));
    let later = ipv6(&[IPV6_FRAGMENT], UDP, [0, 0], Some((9, 181, false)));
    assert!(egress.must_not_leave(&first, &ports, now));
    assert!(egress.must_not_leave(&later, &ports, now));

    let other_first = ipv6(
        &[IPV6_FRAGMENT],
        UDP,
        OTHER.to_be_bytes(),
        Some((10, 0, true)),
    );
    let other_later = ipv6(&[IPV6_FRAGMENT], UDP, [0, 0], Some((10, 181, false)));
    assert!(!egress.must_not_leave(&other_first, &ports, now));
    assert!(!egress.must_not_leave(&other_later, &ports, now));
}

#[test]
fn an_ipv6_answer_behind_extension_headers_is_tied_to_its_port() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();

    let headers = [IPV6_HOP_BY_HOP, IPV6_DESTINATION_OPTIONS];
    assert!(egress.must_not_leave(
        &ipv6(&headers, UDP, FORWARDED.to_be_bytes(), None),
        &ports,
        now
    ));
    assert!(!egress.must_not_leave(&ipv6(&headers, UDP, OTHER.to_be_bytes(), None), &ports, now));
}

#[test]
fn an_icmp_error_from_the_tunnel_address_does_not_leave_and_echo_does() {
    let now = Instant::now();
    let ports = ForwardedPorts::default();
    let mut egress = egress();

    for kind in [3, 11, 12] {
        assert!(
            egress.must_not_leave(&icmp(TUNNEL, kind), &ports, now),
            "type {kind}"
        );
    }
    assert!(!egress.must_not_leave(&icmp(TUNNEL, 0), &ports, now));
    assert!(!egress.must_not_leave(&icmp(TUNNEL, 8), &ports, now));
    assert!(!egress.must_not_leave(&icmp(PHYSICAL, 3), &ports, now));

    for kind in 1..=4 {
        assert!(egress.must_not_leave(&ipv6(&[], ICMPV6, [kind, 0], None), &ports, now));
    }
    assert!(!egress.must_not_leave(&ipv6(&[], ICMPV6, [129, 0], None), &ports, now));
}

#[test]
fn an_authentication_header_cannot_be_tied_to_a_port_and_does_not_leave() {
    let now = Instant::now();
    let ports = ForwardedPorts::default();

    assert!(egress().must_not_leave(&ipv4(AUTHENTICATION_HEADER, TUNNEL, 0, WHOLE), &ports, now));
}

#[test]
fn a_port_an_exit_granted_an_auto_rule_is_forwarded_and_lingers() {
    let now = Instant::now();
    let mut ports = ForwardedPorts::default();
    ports.grant(TransportProtocol::Udp, 61234, GRANT_HOLD, now);
    let answer = ipv4(UDP, TUNNEL, 61234, WHOLE);

    assert!(egress().must_not_leave(&answer, &ports, now + MAPPING_LIFETIME_MAX));
    assert!(!egress().must_not_leave(&answer, &ports, now + GRANT_HOLD));
}

#[test]
fn a_removed_rule_keeps_its_port_for_a_mapping_lifetime() {
    let now = Instant::now();
    let mut ports = forwarded(now);
    ports.set_configured(&[], MAPPING_LIFETIME_MAX, now);
    let answer = ipv4(UDP, TUNNEL, FORWARDED, WHOLE);

    assert!(egress().must_not_leave(&answer, &ports, now + Duration::from_secs(60)));
    assert!(!egress().must_not_leave(&answer, &ports, now + MAPPING_LIFETIME_MAX));
}

#[test]
fn the_set_survives_a_restart_with_what_each_port_has_left() {
    let now = Instant::now();
    let mut before = forwarded(now);
    before.grant(TransportProtocol::Tcp, 61234, GRANT_HOLD, now);
    let lines = before.to_lines(now);

    let later = now + Duration::from_secs(10);
    let mut after = ForwardedPorts::default();
    after.restore_lines(&lines, later);

    assert!(egress().must_not_leave(&ipv4(UDP, TUNNEL, FORWARDED, WHOLE), &after, later));
    assert!(egress().must_not_leave(&ipv4(TCP, TUNNEL, 61234, WHOLE), &after, later));
    assert!(!egress().must_not_leave(
        &ipv4(UDP, TUNNEL, FORWARDED, WHOLE),
        &after,
        later + MAPPING_LIFETIME_MAX
    ));
}
