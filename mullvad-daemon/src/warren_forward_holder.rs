//! Whether a port-forward rule's port is held by an application that cannot
//! answer on it: one outside the tunnel (its answers are dropped, by the
//! firewall on Linux and by the split tunnel on macOS) or one routed to another
//! exit (its answer leaves from that exit's address, or is reset). The user is
//! told, since the forward then works for nobody.
//!
//! The judgement uses what the tunnel uses. On Linux the split tunnel places a
//! process by cgroup when it is launched, so a process is outside the tunnel
//! when it is in the excluded cgroup or one below it (in every mode but
//! include-only: the firewall installs the excluded cgroup's rules whatever the
//! mode, and matches it with `socket cgroupv2 level 1`, which takes in its
//! descendants), or, in include-only mode, when it is in neither the included
//! cgroup nor one below it, whatever the app lists say. An app is routed when
//! its program has an exit in force. A process's cgroup is read from its own
//! `/proc` entry, through the same open directory as its descriptors and its
//! program, so a reused pid cannot mix two processes. Where the host does not
//! say who holds a port, where it keeps no excluded cgroup (cgroup v1), or
//! where a holder's cgroup cannot be read, the verdict is [`Verdict::Untold`],
//! never "nobody".

// Only Linux reads who holds a port today; the judgement compiles everywhere
// so its tests run everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
};

use mullvad_types::app_routing::{AppRoutingSettings, SplitMode};
use talpid_app_routing::app::{AppMatcher, PathFlavor};

/// Why the application holding a rule's port cannot answer on it, with the
/// application's name, shown to the local user only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldOutside {
    /// Outside the tunnel: excluded.
    Excluded { app: String },
    /// Outside the tunnel in include-only mode: not started in the tunnel.
    NotIncluded { app: String },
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

/// A process holding the port: its executable, and the top-level cgroup it is
/// in (`None` when that could not be read).
#[derive(Debug, Clone)]
pub struct Holder {
    pub executable: PathBuf,
    pub cgroup: Option<String>,
}

/// Where the tunnel puts processes, read from the same inputs it uses.
pub struct Placement {
    split_mode: SplitMode,
    /// The excluded cgroup's name under the root; `None` where there is none
    /// (cgroup v1).
    excluded: Option<String>,
    /// The included cgroup's name under the root; `None` when include-only
    /// cannot run, in which case every process is tunnelled.
    included: Option<String>,
    routed: AppMatcher<()>,
}

impl Placement {
    pub fn new(
        routing: &AppRoutingSettings,
        excluded: Option<String>,
        included: Option<String>,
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

/// Unicode characters that change how the text around them shows without
/// showing themselves: the format characters (category Cf: direction marks and
/// overrides, zero-width spaces and joiners, tag characters) and the line and
/// paragraph separators (Zl, Zp).
fn is_direction_mark(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// What one rule's holders come to under `placement`.
pub fn judge(holders: &[Holder], placement: &Placement) -> Verdict {
    let mut untold = false;
    for holder in holders {
        let app = || display_name(&holder.executable);
        let outside = match (&placement.split_mode, &holder.cgroup) {
            // Include-only that cannot run tunnels everything.
            (SplitMode::IncludeOnly, _) if placement.included.is_none() => Some(None),
            (SplitMode::IncludeOnly, Some(cgroup)) => Some(
                (placement.included.as_ref() != Some(cgroup))
                    .then(|| HeldOutside::NotIncluded { app: app() }),
            ),
            // The excluded cgroup's rules are installed in every other mode,
            // Off included.
            (_, Some(cgroup)) if placement.split_mode != SplitMode::IncludeOnly => placement
                .excluded
                .as_ref()
                .map(|excluded| (excluded == cgroup).then(|| HeldOutside::Excluded { app: app() })),
            _ => None,
        };
        match outside {
            Some(Some(held)) => return Verdict::Outside(held),
            Some(None) => {}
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
        IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some() => {
            in_tunnel_pool(IpAddr::V4(ip.to_ipv4_mapped().expect("checked")))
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

/// The cgroup2 a `/proc/<pid>/cgroup` file names, as its first component under
/// the root: the level the firewall matches on. `None` without a cgroup2 line.
fn top_level_cgroup(content: &str) -> Option<String> {
    let path = content.lines().find_map(|line| line.strip_prefix("0::"))?;
    path.trim_start_matches('/')
        .split('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The name of the cgroup2 directory `dir`, the level-1 cgroup the split
/// tunnel created.
fn cgroup_name(dir: &Path) -> Option<String> {
    Some(dir.file_name()?.to_str()?.to_owned())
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
    use std::{
        collections::{HashMap, HashSet},
        os::fd::AsRawFd,
    };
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
            // Processes only: their entries are named by a pid.
            if process
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
                .is_none()
            {
                continue;
            }
            // One open directory for the descriptors, the program and the
            // cgroup: a pid reused while it is read cannot mix two processes.
            let Ok(entry) = std::fs::File::open(process.path()) else {
                continue;
            };
            let through = PathBuf::from(format!("/proc/self/fd/{}", entry.as_raw_fd()));
            let Ok(fds) = std::fs::read_dir(through.join("fd")) else {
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
            let Ok(executable) = std::fs::read_link(through.join("exe")) else {
                continue;
            };
            let cgroup = std::fs::read_to_string(through.join("cgroup"))
                .ok()
                .as_deref()
                .and_then(top_level_cgroup);
            for key in held {
                holders.entry(key).or_default().push(Holder {
                    executable: executable.clone(),
                    cgroup: cgroup.clone(),
                });
            }
        }
    }
    let placement = Placement::new(
        routing,
        excluded.and_then(cgroup_name),
        included.and_then(cgroup_name),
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

    const EXCLUDED: &str = "warren-vpn-exclusions";
    const INCLUDED: &str = "warren-vpn-inclusions";

    fn holder_in(cgroup: Option<&str>) -> Holder {
        Holder {
            executable: PathBuf::from(PROGRAM),
            cgroup: cgroup.map(str::to_owned),
        }
    }

    fn app() -> AppId {
        AppId::parse(PROGRAM).unwrap()
    }

    fn mode(split_mode: SplitMode) -> AppRoutingSettings {
        AppRoutingSettings {
            split_mode,
            ..Default::default()
        }
    }

    fn placement(split_mode: SplitMode, include_only_runs: bool) -> Placement {
        Placement::new(
            &mode(split_mode),
            Some(EXCLUDED.to_owned()),
            include_only_runs.then(|| INCLUDED.to_owned()),
        )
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

    #[test]
    fn a_holder_in_the_excluded_cgroup_is_outside_whatever_the_list_and_the_mode() {
        let mut listed = mode(SplitMode::Exclude);
        listed.excluded_apps.insert(app());
        let exclude = Placement::new(&listed, Some(EXCLUDED.to_owned()), None);
        assert_eq!(judge(&[holder_in(Some(EXCLUDED))], &exclude), excluded());
        // Listed, but launched normally: Linux applies the list at launch.
        assert_eq!(
            judge(&[holder_in(Some("user.slice"))], &exclude),
            Verdict::Inside
        );
        // Off: the excluded cgroup's rules are installed in every mode but
        // include-only, and nothing empties it.
        let off = placement(SplitMode::Off, true);
        assert_eq!(judge(&[holder_in(Some(EXCLUDED))], &off), excluded());
    }

    #[test]
    fn include_only_tells_a_holder_started_outside_the_included_cgroup() {
        let include_only = placement(SplitMode::IncludeOnly, true);
        // Started with `warren-include`, though not listed.
        assert_eq!(
            judge(&[holder_in(Some(INCLUDED))], &include_only),
            Verdict::Inside
        );
        assert_eq!(
            judge(&[holder_in(Some("user.slice"))], &include_only),
            Verdict::Outside(HeldOutside::NotIncluded {
                app: NAME.to_owned()
            })
        );
    }

    #[test]
    fn include_only_that_cannot_run_tunnels_every_holder() {
        let placement = placement(SplitMode::IncludeOnly, false);
        assert_eq!(
            judge(&[holder_in(Some("user.slice"))], &placement),
            Verdict::Inside
        );
    }

    #[test]
    fn a_holder_whose_cgroup_cannot_be_read_is_untold_not_inside() {
        assert_eq!(
            judge(&[holder_in(None)], &placement(SplitMode::IncludeOnly, true)),
            Verdict::Untold
        );
        assert_eq!(
            judge(&[holder_in(None)], &placement(SplitMode::Exclude, true)),
            Verdict::Untold
        );
    }

    #[test]
    fn without_an_excluded_cgroup_the_host_does_not_tell() {
        // cgroup v1 keeps no excluded cgroup2.
        let placement = Placement::new(&mode(SplitMode::Exclude), None, None);
        assert_eq!(
            judge(&[holder_in(Some("user.slice"))], &placement),
            Verdict::Untold
        );
        assert_eq!(judge(&[], &placement), Verdict::Inside);
    }

    #[test]
    fn a_routed_holder_follows_the_exits_in_force() {
        let mut routing = mode(SplitMode::IncludeOnly);
        routing.app_exits_enabled = true;
        routing
            .app_exits
            .insert(app(), ExitChoice::new("se", None).unwrap());
        let placement = Placement::new(&routing, None, Some(INCLUDED.to_owned()));
        assert_eq!(judge(&[holder_in(Some(INCLUDED))], &placement), routed());

        routing.app_exits_enabled = false;
        let placement = Placement::new(&routing, None, Some(INCLUDED.to_owned()));
        assert_eq!(
            judge(&[holder_in(Some(INCLUDED))], &placement),
            Verdict::Inside
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_program_replaced_while_it_runs_is_still_matched_and_named() {
        let mut routing = mode(SplitMode::IncludeOnly);
        routing.app_exits_enabled = true;
        routing
            .app_exits
            .insert(app(), ExitChoice::new("se", None).unwrap());
        let placement = Placement::new(&routing, None, None);
        let replaced = Holder {
            executable: PathBuf::from(format!("{PROGRAM} (deleted)")),
            ..holder_in(Some("user.slice"))
        };

        assert_eq!(judge(&[replaced], &placement), routed());
    }

    #[test]
    fn the_name_shown_carries_no_control_format_or_separator_character_and_is_bounded() {
        let hostile = PathBuf::from("/tmp").join("ev\u{1b}[2Jil\u{202E}gpj.exe\u{7}");
        assert_eq!(display_name(&hostile), "ev[2Jilgpj.exe");
        // Zero-width space and joiner, a tag character, the line and
        // paragraph separators, a byte order mark.
        let hidden =
            PathBuf::from("/tmp").join("a\u{200B}b\u{200D}c\u{E0041}d\u{2028}e\u{2029}f\u{FEFF}g");
        assert_eq!(display_name(&hidden), "abcdefg");

        let long = PathBuf::from("/tmp").join("x".repeat(500));
        assert_eq!(display_name(&long).chars().count(), NAME_MAX_CHARS);
    }

    #[test]
    fn the_cgroup_of_a_process_is_its_first_component_under_the_root() {
        assert_eq!(
            top_level_cgroup("0::/warren-vpn-exclusions/inner\n").as_deref(),
            Some("warren-vpn-exclusions")
        );
        assert_eq!(
            top_level_cgroup("12:pids:/x\n0::/user.slice/user-1000.slice\n").as_deref(),
            Some("user.slice")
        );
        assert_eq!(top_level_cgroup("0::/\n"), None);
        assert_eq!(top_level_cgroup("3:cpu:/x\n"), None);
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
    fn a_tunnel_address_mapped_into_ipv6_receives() {
        // ::ffff:10.66.0.5, as a tcp6 table prints it.
        let table = "\
  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0000000000000000FFFF00000500420A:1AE5 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 301
";
        assert_eq!(
            receiving_sockets(table, true),
            vec![Bound {
                port: 6885,
                inode: 301
            }]
        );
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

    #[cfg(target_os = "linux")]
    mod linux {
        use super::*;

        fn routing_to_self(split_mode: SplitMode) -> AppRoutingSettings {
            let mut routing = mode(split_mode);
            routing.app_exits_enabled = true;
            let me = std::env::current_exe().unwrap();
            routing.app_exits.insert(
                AppId::parse(me.to_str().unwrap()).unwrap(),
                ExitChoice::new("se", None).unwrap(),
            );
            routing
        }

        fn my_name() -> String {
            display_name(&std::env::current_exe().unwrap())
        }

        /// The cgroup2 directory this test process runs in, as the split
        /// tunnel hands its own cgroup's directory in.
        fn my_cgroup_dir() -> PathBuf {
            let name = top_level_cgroup(&std::fs::read_to_string("/proc/self/cgroup").unwrap())
                .expect("a cgroup2 host");
            PathBuf::from("/sys/fs/cgroup").join(name)
        }

        fn query(port: u16, tcp: bool, udp: bool) -> PortQuery {
            PortQuery { port, tcp, udp }
        }

        #[test]
        fn a_port_this_process_holds_is_judged_for_each_transport() {
            let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let udp = std::net::UdpSocket::bind(("0.0.0.0", port)).unwrap();
            let routed = Verdict::Outside(HeldOutside::Routed { app: my_name() });

            let verdicts = linux_forward_judge(
                &routing_to_self(SplitMode::Off),
                None,
                None,
                &[
                    query(port, true, false),
                    query(port, false, true),
                    query(port, true, true),
                ],
            );

            assert_eq!(verdicts, vec![routed; 3]);
            drop(udp);
        }

        #[test]
        fn a_udp_rule_whose_port_only_tcp_holds_is_inside_and_a_tcp_one_is_not() {
            let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
            let port = listener.local_addr().unwrap().port();

            let verdicts = linux_forward_judge(
                &routing_to_self(SplitMode::Off),
                None,
                None,
                &[query(port, false, true), query(port, true, false)],
            );

            assert_eq!(
                verdicts,
                vec![
                    Verdict::Inside,
                    Verdict::Outside(HeldOutside::Routed { app: my_name() })
                ]
            );
        }

        #[test]
        fn a_holder_in_the_cgroup_the_split_tunnel_hands_in_is_judged_by_it() {
            let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let mine = my_cgroup_dir();
            let other = PathBuf::from("/sys/fs/cgroup/warren-vpn-test-elsewhere");
            let judged = |split_mode, excluded: Option<&Path>, included: Option<&Path>| {
                linux_forward_judge(
                    &mode(split_mode),
                    excluded,
                    included,
                    &[query(port, true, false)],
                )
                .remove(0)
            };

            assert_eq!(
                judged(SplitMode::Exclude, Some(mine.as_path()), None),
                Verdict::Outside(HeldOutside::Excluded { app: my_name() })
            );
            assert_eq!(
                judged(SplitMode::Off, Some(mine.as_path()), None),
                Verdict::Outside(HeldOutside::Excluded { app: my_name() })
            );
            assert_eq!(
                judged(SplitMode::Exclude, Some(other.as_path()), None),
                Verdict::Inside
            );
            assert_eq!(
                judged(
                    SplitMode::IncludeOnly,
                    Some(other.as_path()),
                    Some(mine.as_path())
                ),
                Verdict::Inside
            );
            assert_eq!(
                judged(
                    SplitMode::IncludeOnly,
                    Some(other.as_path()),
                    Some(other.as_path())
                ),
                Verdict::Outside(HeldOutside::NotIncluded { app: my_name() })
            );
        }
    }
}
