//! Whether a port-forward rule's port is held by an application that cannot
//! answer on it: one outside the tunnel (its answers are dropped, by the
//! firewall on Linux and by the split tunnel on macOS) or one routed to another
//! exit (its answer leaves from that exit's address, or is reset). The user is
//! told, since the forward then works for nobody.
//!
//! The judgement uses what the tunnel uses. On Linux the split tunnel places a
//! process by cgroup when it is launched, so a process is outside the tunnel
//! when it is in the excluded cgroup (exclude mode) or absent from the included
//! one (include-only mode), whatever the app lists say; an app is routed when
//! its program has an exit in force. Where the host does not say who holds a
//! port, or where it keeps no excluded cgroup (cgroup v1), the verdict is
//! [`Verdict::Untold`], never "nobody".

// Only Linux reads who holds a port today; the judgement compiles everywhere
// so its tests run everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::{
    collections::HashSet,
    net::IpAddr,
    path::{Path, PathBuf},
};

use mullvad_types::app_routing::{AppRoutingSettings, SplitMode};
use talpid_app_routing::app::{AppMatcher, PathFlavor};

/// Why the application holding a rule's port cannot answer on it, with the
/// application's name, shown to the local user only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldOutside {
    /// Outside the tunnel: excluded, or in include-only mode not included.
    Excluded { app: String },
    /// Routed to another exit.
    Routed { app: String },
}

/// What is known about the holders of one rule's port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// An application that cannot answer on the port holds it.
    Outside(HeldOutside),
    /// Every holder answers through the tunnel, or nothing holds the port.
    Inside,
    /// This host does not say who holds the port, or where its processes go.
    Untold,
}

/// A process holding the port: its pid and executable.
#[derive(Debug, Clone)]
pub struct Holder {
    pub pid: u32,
    pub executable: PathBuf,
}

/// Where the tunnel puts processes, read from the same inputs it uses.
pub struct Placement {
    split_mode: SplitMode,
    /// Pids of the excluded cgroup; `None` where there is none (cgroup v1).
    excluded: Option<HashSet<u32>>,
    /// Pids of the included cgroup; `None` when include-only cannot run, in
    /// which case every process is tunnelled.
    included: Option<HashSet<u32>>,
    routed: AppMatcher<()>,
}

impl Placement {
    pub fn new(
        routing: &AppRoutingSettings,
        excluded: Option<HashSet<u32>>,
        included: Option<HashSet<u32>>,
    ) -> Self {
        let routed = routing
            .effective_app_exits()
            .into_keys()
            .map(|app| (app.as_str(), ()))
            .collect::<Vec<_>>();
        Self {
            split_mode: routing.split_mode,
            excluded,
            included,
            routed: AppMatcher::new(PathFlavor::HOST, routed),
        }
    }
}

/// The program a process runs, as the app lists name it: a program replaced
/// on disk while it runs reads `<path> (deleted)` from `/proc`.
fn program_of(executable: &Path) -> &Path {
    executable
        .to_str()
        .and_then(|path| path.strip_suffix(" (deleted)"))
        .map_or(executable, Path::new)
}

/// Longest application name shown, in characters.
const NAME_MAX_CHARS: usize = 64;

/// The name the user is shown for `executable`: its file name, without the
/// control and text-direction characters a file name may carry (the CLI
/// prints it to a terminal as it is), and at most [`NAME_MAX_CHARS`] long.
pub fn display_name(executable: &Path) -> String {
    let name = program_of(executable)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.chars()
        .filter(|c| !c.is_control() && !is_direction_mark(*c))
        .take(NAME_MAX_CHARS)
        .collect()
}

/// Unicode characters that reorder the text around them.
fn is_direction_mark(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// What one rule's holders come to under `placement`.
pub fn judge(holders: &[Holder], placement: &Placement) -> Verdict {
    let mut untold = false;
    for holder in holders {
        let outside = match placement.split_mode {
            SplitMode::Off => Some(false),
            SplitMode::Exclude => placement
                .excluded
                .as_ref()
                .map(|pids| pids.contains(&holder.pid)),
            SplitMode::IncludeOnly => Some(
                placement
                    .included
                    .as_ref()
                    .is_some_and(|pids| !pids.contains(&holder.pid)),
            ),
        };
        let app = || display_name(&holder.executable);
        match outside {
            Some(true) => return Verdict::Outside(HeldOutside::Excluded { app: app() }),
            Some(false) => {}
            None => untold = true,
        }
        if placement
            .routed
            .lookup(program_of(&holder.executable).as_os_str())
            .is_some()
        {
            return Verdict::Outside(HeldOutside::Routed { app: app() });
        }
    }
    if untold {
        Verdict::Untold
    } else {
        Verdict::Inside
    }
}

/// One socket of a `/proc/net/{tcp,udp}[6]` table that may receive what a
/// forward delivers.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Bound {
    port: u16,
    inode: u64,
}

/// The sockets of one `/proc/net` table that can receive forwarded traffic:
/// bound to every address or to a tunnel address, not connected to a peer,
/// and for TCP listening.
fn receiving_sockets(table: &str, tcp: bool) -> Vec<Bound> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (local, remote, state, inode) = (
                fields.get(1)?,
                fields.get(2)?,
                fields.get(3)?,
                fields.get(9)?,
            );
            let (local_ip, local_port) = proc_address(local)?;
            let (remote_ip, remote_port) = proc_address(remote)?;
            // 0A is TCP_LISTEN. A UDP socket with a peer receives from that
            // peer only.
            let receives = if tcp {
                *state == "0A"
            } else {
                remote_ip.is_unspecified() && remote_port == 0
            };
            let reachable = local_ip.is_unspecified() || in_tunnel_pool(local_ip);
            (receives && reachable).then_some(Bound {
                port: local_port,
                inode: inode.parse().ok()?,
            })
        })
        .collect()
}

/// An address and port as `/proc/net` prints them: the address as 32-bit
/// words in host order, in hex, then the port in hex.
fn proc_address(field: &str) -> Option<(IpAddr, u16)> {
    let (address, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let word = |hex: &str| u32::from_str_radix(hex, 16).ok().map(u32::to_ne_bytes);
    let ip = match address.len() {
        8 => IpAddr::from(word(address)?),
        32 => {
            let mut bytes = [0u8; 16];
            for (i, chunk) in bytes.chunks_mut(4).enumerate() {
                chunk.copy_from_slice(&word(address.get(i * 8..i * 8 + 8)?)?);
            }
            IpAddr::from(bytes)
        }
        _ => return None,
    };
    Some((ip, port))
}

/// Whether `ip` is a tunnel address.
fn in_tunnel_pool(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let pool = u32::from(talpid_warren_tunnel::TUNNEL_POOL_NETWORK);
            let mask = u32::MAX << (32 - u32::from(talpid_warren_tunnel::TUNNEL_POOL_PREFIX));
            u32::from(ip) & mask == pool & mask
        }
        IpAddr::V6(ip) => {
            let pool = u128::from(talpid_warren_tunnel::TUNNEL_POOL_NETWORK_V6);
            let mask = u128::MAX << (128 - u32::from(talpid_warren_tunnel::TUNNEL_POOL_PREFIX_V6));
            u128::from(ip) & mask == pool & mask
        }
    }
}

/// A port to judge: the rule it belongs to and the transports it forwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortQuery {
    pub port: u16,
    pub tcp: bool,
    pub udp: bool,
}

/// The pids listed in a cgroup2 directory's `cgroup.procs`, read through a
/// descriptor of its own: the split tunnel moves processes through its own,
/// and a read through a copy of it would share, and move, its offset.
pub fn cgroup_pids(cgroup: &Path) -> std::io::Result<HashSet<u32>> {
    Ok(std::fs::read_to_string(cgroup.join("cgroup.procs"))?
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect())
}

/// Judges every query in one pass: the four socket tables read once, and one
/// walk of the processes' descriptors. Run it off the async runtime.
#[cfg(target_os = "linux")]
pub fn linux_forward_judge(
    routing: &AppRoutingSettings,
    excluded: Option<&Path>,
    included: Option<&Path>,
    queries: &[PortQuery],
) -> Vec<Verdict> {
    use std::collections::HashMap;
    let wanted: HashSet<(bool, u16)> = queries
        .iter()
        .flat_map(|q| {
            [(true, q.port)]
                .into_iter()
                .filter(|_| q.tcp)
                .chain([(false, q.port)].into_iter().filter(|_| q.udp))
        })
        .collect();
    let mut by_inode: HashMap<u64, (bool, u16)> = HashMap::new();
    for (table, tcp) in [
        ("/proc/net/tcp", true),
        ("/proc/net/tcp6", true),
        ("/proc/net/udp", false),
        ("/proc/net/udp6", false),
    ] {
        let Ok(content) = std::fs::read_to_string(table) else {
            continue;
        };
        for bound in receiving_sockets(&content, tcp) {
            if wanted.contains(&(tcp, bound.port)) {
                by_inode.insert(bound.inode, (tcp, bound.port));
            }
        }
    }
    let mut holders: HashMap<(bool, u16), Vec<Holder>> = HashMap::new();
    if !by_inode.is_empty()
        && let Ok(processes) = std::fs::read_dir("/proc")
    {
        for process in processes.flatten() {
            let Some(pid) = process
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(fds) = std::fs::read_dir(process.path().join("fd")) else {
                continue;
            };
            let held: HashSet<(bool, u16)> = fds
                .flatten()
                .filter_map(|fd| {
                    let target = std::fs::read_link(fd.path()).ok()?;
                    let inode = target
                        .to_str()?
                        .strip_prefix("socket:[")?
                        .strip_suffix(']')?
                        .parse()
                        .ok()?;
                    by_inode.get(&inode).copied()
                })
                .collect();
            if held.is_empty() {
                continue;
            }
            let Ok(executable) = std::fs::read_link(process.path().join("exe")) else {
                continue;
            };
            for key in held {
                holders.entry(key).or_default().push(Holder {
                    pid,
                    executable: executable.clone(),
                });
            }
        }
    }
    let placement = Placement::new(
        routing,
        excluded.and_then(|dir| cgroup_pids(dir).ok()),
        included.and_then(|dir| cgroup_pids(dir).ok()),
    );
    queries
        .iter()
        .map(|q| {
            let mut of_port = Vec::new();
            for (tcp, wanted) in [(true, q.tcp), (false, q.udp)] {
                if wanted && let Some(found) = holders.get(&(tcp, q.port)) {
                    of_port.extend(found.iter().cloned());
                }
            }
            judge(&of_port, &placement)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mullvad_types::app_routing::{AppId, ExitChoice};

    // An app is a path in the host's convention, and named by its file name.
    #[cfg(not(windows))]
    const PROGRAM: &str = "/usr/bin/peer-app";
    #[cfg(not(windows))]
    const NAME: &str = "peer-app";
    #[cfg(windows)]
    const PROGRAM: &str = r"C:\Program Files\Peer\peer-app.exe";
    #[cfg(windows)]
    const NAME: &str = "peer-app.exe";

    fn holder(pid: u32) -> Holder {
        Holder {
            pid,
            executable: PathBuf::from(PROGRAM),
        }
    }

    fn app() -> AppId {
        AppId::parse(PROGRAM).unwrap()
    }

    fn pids(of: &[u32]) -> Option<HashSet<u32>> {
        Some(of.iter().copied().collect())
    }

    fn excluded() -> Verdict {
        Verdict::Outside(HeldOutside::Excluded {
            app: NAME.to_owned(),
        })
    }

    fn routed() -> Verdict {
        Verdict::Outside(HeldOutside::Routed {
            app: NAME.to_owned(),
        })
    }

    fn mode(split_mode: SplitMode) -> AppRoutingSettings {
        AppRoutingSettings {
            split_mode,
            ..Default::default()
        }
    }

    #[test]
    fn exclude_mode_tells_a_holder_in_the_excluded_cgroup_whatever_the_list_says() {
        let mut routing = mode(SplitMode::Exclude);
        routing.excluded_apps.insert(app());
        let placement = Placement::new(&routing, pids(&[42]), None);

        assert_eq!(judge(&[holder(42)], &placement), excluded());
        // Listed, but launched normally: Linux applies the list at launch
        // only, so this one is tunnelled.
        assert_eq!(judge(&[holder(43)], &placement), Verdict::Inside);
    }

    #[test]
    fn include_only_tells_a_holder_absent_from_the_included_cgroup() {
        let routing = mode(SplitMode::IncludeOnly);
        let placement = Placement::new(&routing, pids(&[]), pids(&[42]));

        // Started with `warren-include`, though not listed.
        assert_eq!(judge(&[holder(42)], &placement), Verdict::Inside);
        assert_eq!(judge(&[holder(43)], &placement), excluded());
    }

    #[test]
    fn include_only_that_cannot_run_tunnels_every_holder() {
        let placement = Placement::new(&mode(SplitMode::IncludeOnly), pids(&[]), None);

        assert_eq!(judge(&[holder(43)], &placement), Verdict::Inside);
    }

    #[test]
    fn without_an_excluded_cgroup_the_host_does_not_tell() {
        // cgroup v1 keeps no excluded cgroup to read.
        let placement = Placement::new(&mode(SplitMode::Exclude), None, None);

        assert_eq!(judge(&[holder(42)], &placement), Verdict::Untold);
        assert_eq!(judge(&[], &placement), Verdict::Inside);
    }

    #[test]
    fn a_routed_holder_follows_the_exits_in_force() {
        let mut routing = mode(SplitMode::IncludeOnly);
        routing.app_exits_enabled = true;
        routing
            .app_exits
            .insert(app(), ExitChoice::new("se", None).unwrap());
        // Included by its exit, and launched into the included cgroup.
        let placement = Placement::new(&routing, pids(&[]), pids(&[42]));
        assert_eq!(judge(&[holder(42)], &placement), routed());

        routing.app_exits_enabled = false;
        let placement = Placement::new(&routing, pids(&[]), pids(&[42]));
        assert_eq!(judge(&[holder(42)], &placement), Verdict::Inside);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_program_replaced_while_it_runs_is_still_matched_and_named() {
        let mut routing = mode(SplitMode::Off);
        routing.app_exits_enabled = true;
        routing
            .app_exits
            .insert(app(), ExitChoice::new("se", None).unwrap());
        let placement = Placement::new(&routing, None, None);
        let replaced = Holder {
            pid: 42,
            executable: PathBuf::from(format!("{PROGRAM} (deleted)")),
        };

        assert_eq!(judge(&[replaced], &placement), routed());
    }

    #[test]
    fn the_name_shown_carries_no_control_or_direction_character_and_is_bounded() {
        let hostile = PathBuf::from("/tmp").join("ev\u{1b}[2Jil\u{202E}gpj.exe\u{7}");
        assert_eq!(display_name(&hostile), "ev[2Jilgpj.exe");

        let long = PathBuf::from("/tmp").join("x".repeat(500));
        assert_eq!(display_name(&long).chars().count(), NAME_MAX_CHARS);
    }

    const TCP_TABLE: &str = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:1AE1 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 101
   1: 0100007F:1AE2 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 102
   2: 0500420A:1AE3 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 103
   3: 00000000:1AE4 0100007F:D431 01 00000000:00000000 00:00000000 00000000     0        0 104
";

    #[test]
    fn only_a_listening_socket_on_every_address_or_a_tunnel_address_receives() {
        let ports: Vec<u16> = receiving_sockets(TCP_TABLE, true)
            .into_iter()
            .map(|bound| bound.port)
            .collect();

        // 6881 on 0.0.0.0 and 6883 on 10.66.0.5 listen; 6882 is bound to
        // loopback only, and 6884 is an established connection.
        assert_eq!(ports, vec![6881, 6883]);
    }

    #[test]
    fn a_udp_socket_connected_to_a_peer_does_not_receive() {
        let table = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
   0: 00000000:1AE1 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 201 2 0 0
   1: 00000000:1AE1 0100007F:D431 01 00000000:00000000 00:00000000 00000000     0        0 202 2 0 0
";

        assert_eq!(
            receiving_sockets(table, false),
            vec![Bound {
                port: 6881,
                inode: 201
            }]
        );
    }

    #[test]
    fn a_cgroup_is_read_through_a_descriptor_of_its_own() {
        // The split tunnel's handle on `cgroup.procs` is shared by every
        // copy of it, offset included: a judge reading through a copy while
        // a clear lists the cgroup would cut that list short.
        use std::io::{Read, Seek, SeekFrom};
        let dir = std::env::temp_dir().join(format!(
            "warren-forward-cgroup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("cgroup.procs"), "101\n202\n303\n").unwrap();
        let mut shared = std::fs::File::open(dir.join("cgroup.procs")).unwrap();
        shared.seek(SeekFrom::Start(4)).unwrap();

        let judged = cgroup_pids(&dir).unwrap();

        assert_eq!(judged, [101, 202, 303].into_iter().collect());
        let mut rest = String::new();
        shared.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "202\n303\n", "the shared offset did not move");
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::*;

        fn routing_to_self() -> AppRoutingSettings {
            let mut routing = mode(SplitMode::Off);
            routing.app_exits_enabled = true;
            let me = std::env::current_exe().unwrap();
            routing.app_exits.insert(
                AppId::parse(me.to_str().unwrap()).unwrap(),
                ExitChoice::new("se", None).unwrap(),
            );
            routing
        }

        fn routed_to_self() -> Verdict {
            let me = std::env::current_exe().unwrap();
            Verdict::Outside(HeldOutside::Routed {
                app: display_name(&me),
            })
        }

        #[test]
        fn a_port_this_process_holds_is_judged_for_each_transport() {
            let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let udp = std::net::UdpSocket::bind(("0.0.0.0", port)).unwrap();
            let routing = routing_to_self();
            let query = |tcp, udp| PortQuery { port, tcp, udp };

            let verdicts = linux_forward_judge(
                &routing,
                None,
                None,
                &[query(true, false), query(false, true), query(true, true)],
            );

            assert_eq!(verdicts, vec![routed_to_self(); 3]);
            drop(udp);
        }

        #[test]
        fn a_udp_rule_whose_port_only_tcp_holds_is_inside() {
            let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
            let port = listener.local_addr().unwrap().port();

            let verdicts = linux_forward_judge(
                &routing_to_self(),
                None,
                None,
                &[PortQuery {
                    port,
                    tcp: false,
                    udp: true,
                }],
            );

            assert_eq!(verdicts, vec![Verdict::Inside]);
        }
    }
}
