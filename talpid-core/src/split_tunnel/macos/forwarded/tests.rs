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

const UNIX_NOW: u64 = 1_800_000_000;

#[test]
fn the_set_survives_a_restart_and_a_restart_extends_nothing() {
    let now = Instant::now();
    let mut before = forwarded(now);
    before.grant(TransportProtocol::Tcp, 61234, GRANT_HOLD, now);
    let lines = before.to_lines(now, UNIX_NOW);

    // Restarted ten seconds later: what is left is ten seconds less.
    let later = now + Duration::from_secs(10);
    let mut after = ForwardedPorts::default();
    after.restore_lines(&lines, later, UNIX_NOW + 10);

    assert!(egress().must_not_leave(&ipv4(UDP, TUNNEL, FORWARDED, WHOLE), &after, later));
    assert!(egress().must_not_leave(&ipv4(TCP, TUNNEL, 61234, WHOLE), &after, later));
    let udp_lapse = later + MAPPING_LIFETIME_MAX - Duration::from_secs(10);
    assert!(!egress().must_not_leave(&ipv4(UDP, TUNNEL, FORWARDED, WHOLE), &after, udp_lapse));
}

#[test]
fn a_hostile_kept_set_neither_crashes_nor_holds_a_port_past_the_hold() {
    let now = Instant::now();
    let mut ports = ForwardedPorts::default();
    let lines = format!(
        "u 1000 {}\nu 1001 -5\nu 1002 garbage\nx 1003 {}\nu 0 {}\nu 99999 {}\n\u{0}\u{fffd}",
        u64::MAX,
        UNIX_NOW + 60,
        UNIX_NOW + 60,
        UNIX_NOW + 60,
    );

    ports.restore_lines(&lines, now, UNIX_NOW);

    let held = |port| egress().must_not_leave(&ipv4(UDP, TUNNEL, port, WHOLE), &ports, now);
    assert!(held(1000), "a huge expiry holds the port");
    assert!(
        !egress().must_not_leave(&ipv4(UDP, TUNNEL, 1000, WHOLE), &ports, now + GRANT_HOLD),
        "but no longer than the hold"
    );
    for port in [1001, 1002, 1003] {
        assert!(!held(port), "line for {port} is not a port held");
    }
}

#[test]
fn a_kept_set_longer_than_its_bound_is_read_up_to_the_bound() {
    let now = Instant::now();
    let mut ports = ForwardedPorts::default();
    let lines: String = (1..=u16::try_from(RESTORED_MAX + 10).unwrap())
        .map(|port| format!("u {port} {}\n", UNIX_NOW + 60))
        .collect();

    ports.restore_lines(&lines, now, UNIX_NOW);

    let held = |port| egress().must_not_leave(&ipv4(UDP, TUNNEL, port, WHOLE), &ports, now);
    assert!(held(u16::try_from(RESTORED_MAX).unwrap()));
    assert!(!held(u16::try_from(RESTORED_MAX + 1).unwrap()));
}

fn scratch() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "warren-forwarded-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    dir
}

fn my_uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

#[test]
fn the_kept_set_is_created_readable_by_its_owner_only_and_removed_when_empty() {
    use std::os::unix::fs::PermissionsExt;
    let path = scratch().join(STORE_FILE);

    write_store(&path, "u 47001 1800000000\n").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(
        read_store(&path, my_uid()).as_deref(),
        Some("u 47001 1800000000\n")
    );

    write_store(&path, "").unwrap();
    assert!(!path.exists());
}

#[test]
fn a_kept_set_is_trusted_only_as_a_regular_file_of_its_owner() {
    let dir = scratch();
    let path = dir.join(STORE_FILE);
    std::fs::write(&path, "u 47001 1800000000\n").unwrap();
    assert!(
        read_store(&path, my_uid() + 1).is_none(),
        "another owner's file"
    );

    let link = dir.join("linked");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(read_store(&link, my_uid()).is_none(), "a symbolic link");

    let directory = dir.join("directory");
    std::fs::create_dir(&directory).unwrap();
    assert!(read_store(&directory, my_uid()).is_none(), "a directory");
}

#[test]
fn a_huge_kept_set_is_read_only_up_to_its_byte_bound() {
    let path = scratch().join(STORE_FILE);
    std::fs::write(&path, vec![b'u'; 10 * 1024 * 1024]).unwrap();

    let read = read_store(&path, my_uid()).unwrap();

    assert_eq!(read.len() as u64, STORE_BYTES_MAX);
}

fn snapshot(generation: u64, lines: &str, lapses_at: Option<Instant>) -> Snapshot {
    Snapshot {
        generation,
        lines: lines.to_owned(),
        lapses_at,
    }
}

/// A writer whose writes are recorded, each one waiting for `gate` to let it
/// through, and which says on `entered` when a write starts.
struct Gated {
    writer: StoreWriter,
    record: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    gate: std::sync::mpsc::Sender<()>,
    entered: std::sync::mpsc::Receiver<()>,
}

fn gated_writer(current: Snapshot) -> Gated {
    let record = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (gate, gate_rx) = std::sync::mpsc::channel::<()>();
    let (entered_tx, entered) = std::sync::mpsc::channel::<()>();
    let recorded = std::sync::Arc::clone(&record);
    let writer = StoreWriter::spawn(
        move |lines: &str| {
            let _ = entered_tx.send(());
            let _ = gate_rx.recv();
            recorded.lock().unwrap().push(lines.to_owned());
        },
        move || current.clone(),
    );
    Gated {
        writer,
        record,
        gate,
        entered,
    }
}

fn eventually(what: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if what() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn a_change_returns_while_the_disk_is_still_writing() {
    let Gated {
        writer,
        record,
        gate,
        ..
    } = gated_writer(snapshot(0, "", None));
    let (done_tx, done) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
        writer.submit(snapshot(1, "u 47001 1800000000\n", None));
        let _ = done_tx.send(writer);
    });

    let returned = done.recv_timeout(Duration::from_secs(2));
    let _ = gate.send(());
    assert!(returned.is_ok(), "the change waited for the disk");
    assert!(eventually(|| record.lock().unwrap().len() == 1));
}

#[test]
fn an_earlier_state_never_overwrites_a_later_one_on_disk() {
    let Gated {
        writer,
        record,
        gate,
        entered,
    } = gated_writer(snapshot(0, "", None));

    writer.submit(snapshot(2, "two", None));
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    writer.submit(snapshot(1, "one", None));
    writer.submit(snapshot(3, "three", None));
    for _ in 0..3 {
        let _ = gate.send(());
    }

    assert!(eventually(|| record.lock().unwrap().len() == 2));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(*record.lock().unwrap(), vec!["two", "three"]);
}

#[test]
fn the_kept_set_is_removed_when_its_last_port_lapses() {
    let Gated {
        writer,
        record,
        gate,
        ..
    } = gated_writer(snapshot(1, "", None));
    for _ in 0..2 {
        let _ = gate.send(());
    }

    writer.submit(snapshot(
        1,
        "u 47001 1800000000\n",
        Some(Instant::now() + Duration::from_millis(100)),
    ));

    assert!(
        eventually(|| record.lock().unwrap().len() == 2),
        "{:?}",
        record.lock().unwrap()
    );
    assert_eq!(*record.lock().unwrap(), vec!["u 47001 1800000000\n", ""]);
}

#[test]
fn a_set_lapses_when_its_last_held_port_does_and_never_while_a_rule_names_one() {
    let now = Instant::now();
    let mut ports = ForwardedPorts::default();
    assert_eq!(ports.lapses_at(now), None);

    ports.grant(
        TransportProtocol::Udp,
        FORWARDED,
        Duration::from_secs(10),
        now,
    );
    ports.grant(TransportProtocol::Tcp, OTHER, Duration::from_secs(20), now);
    assert_eq!(ports.lapses_at(now), Some(now + Duration::from_secs(20)));
    assert_eq!(ports.lapses_at(now + Duration::from_secs(20)), None);

    ports.set_configured(
        &[(TransportProtocol::Udp, FORWARDED)],
        MAPPING_LIFETIME_MAX,
        now,
    );
    assert_eq!(ports.lapses_at(now), None);
}

#[test]
fn each_time_the_fragment_table_fills_it_is_counted_once() {
    let now = Instant::now();
    let ports = forwarded(now);
    let mut egress = egress();
    let fill = |egress: &mut ExcludedEgress, at: Instant, base: u16| {
        for id in 0..=u16::try_from(FRAGMENT_CAPACITY).unwrap() + 5 {
            egress.must_not_leave(
                &ipv4(UDP, TUNNEL, FORWARDED, (base.wrapping_add(id), true, 0)),
                &ports,
                at,
            );
        }
    };

    fill(&mut egress, now, 0);
    assert_eq!(egress.fragments.full_events, 1);
    fill(&mut egress, now + FRAGMENT_MEMORY, 30_000);
    assert_eq!(egress.fragments.full_events, 2);
}
