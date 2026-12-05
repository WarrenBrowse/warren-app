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
//! cgroup nor one below it, whatever the app lists say. A build without the
//! `cgroup2` feature, the one the repo ships, excludes through a net_cls v1
//! cgroup instead: the firewall matches the class id the kernel stamps on a
//! process's packets (`meta cgroup`), so a process is excluded when its net_cls
//! cgroup carries the split tunnel's class id ([`NetClsExclusion`]), the
//! excluded cgroup's or a child's that inherited it. Include-only that
//! cannot run falls back to exclude mode, excluded cgroup included. The
//! firewall matches a cgroup at level 1 of the whole hierarchy, so one that
//! sits deeper (a `TALPID_CGROUP2_FS` naming a cgroup other than the root, or
//! a daemon in a cgroup namespace of its own) selects no process, and is
//! judged so. An app is routed by the route plan in force, not by the exit it
//! was given ([`RouteInForce`]): an exit the main connection already matches
//! leaves it in the main session, and an exit no session can serve blocks it
//! (it never falls back to the main session). A process's cgroup is read from its own
//! `/proc` entry, through the same open directory as its descriptors and its
//! program, so a reused pid cannot mix two processes. Where the host does not
//! say who holds a port, where the split tunnel keeps no excluded cgroup in
//! either mechanism, or where a holder's cgroup cannot be read, the verdict is
//! [`Verdict::Untold`], never "nobody".
//!
//! macOS and Windows list every socket with its owner ([`table_forward_judge`]).
//! The Windows split tunnel driver names the processes it excludes, children
//! included, so a holder would be judged by that list. The macOS split tunnel
//! excludes a program under a listed app and the children of an excluded
//! process; a path tells only the first, so a holder running another program
//! would be untold there ([`listed_by_path`]). Include-only is not judged on
//! either. The daemon wires neither: no real host has shown that a holder
//! either split tunnel excludes cannot answer a forward, and a warning shown
//! to the user must be true, so both stay untold until one does.
//!
//! On Linux the firewall makes the verdict true in include-only: a connection
//! the tunnel delivers to a socket outside the included cgroup is dropped,
//! and an included socket's is answered through the tunnel
//! (`talpid-core` `firewall/linux.rs`, `forwarded_inbound_kernel_tests`).

// Each host reads who holds a port its own way (Linux from `/proc`, macOS and
// Windows from their socket tables), so the others' readers are dead code on
// it; the judgement compiles everywhere so its tests run everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::{
    net::IpAddr,
    path::{Path, PathBuf},
};

use mullvad_types::app_routing::{AppId, AppRoutingSettings, SplitMode};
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
    /// Given an exit no session can serve now (no server there, the session
    /// limit, no token): its traffic is blocked, never sent through the main
    /// session.
    RoutedUnavailable { app: String },
}

/// How a routed application's traffic leaves now, by the route plan in force
/// (`warren-app-routes`), whatever exit it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteInForce {
    /// Its exit is the main connection's: the main session carries it.
    Main,
    /// Its own route session carries it, through another exit.
    Elsewhere,
    /// No session can carry it: its traffic is blocked.
    Blocked,
}

/// Every app given an exit, with the route in force for it.
pub type RoutesInForce = Vec<(AppId, RouteInForce)>;

/// The exits given, taken to be in force: what is known before a route plan.
pub fn configured_routes(routing: &AppRoutingSettings) -> RoutesInForce {
    routing
        .effective_app_exits()
        .into_keys()
        .map(|app| (app.clone(), RouteInForce::Elsewhere))
        .collect()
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
    /// The class id of its net_cls v1 cgroup, read only where the split tunnel
    /// excludes through net_cls.
    pub net_cls_classid: Option<u32>,
    /// Whether the split tunnel lists the process as excluded, where it keeps
    /// such a list (the Windows driver, which follows a process's children).
    /// `None` where it does not, or where the list could not be read.
    pub listed_excluded: Option<bool>,
}

/// The net_cls v1 exclusion a build without the `cgroup2` feature uses: the
/// hierarchy's mount, where a process's net_cls cgroup is found, and the class
/// id the firewall drops or lets out (`meta cgroup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetClsExclusion {
    pub root: PathBuf,
    pub classid: u32,
}

/// What the firewall's `socket cgroupv2 level 1` match on one split tunnel
/// cgroup selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selected {
    /// The processes in the level-1 cgroup of this name, and below it.
    Cgroup(String),
    /// None: the cgroup is not at level 1 of the hierarchy.
    Nothing,
}

impl Selected {
    fn takes_in(&self, cgroup: &str) -> bool {
        matches!(self, Selected::Cgroup(name) if name == cgroup)
    }
}

/// Where the tunnel puts processes, read from the same inputs it uses.
pub struct Placement {
    split_mode: SplitMode,
    /// What the excluded cgroup's rules select; `None` where there is no
    /// excluded cgroup2 (cgroup v1).
    excluded: Option<Selected>,
    /// The class id the excluded net_cls v1 cgroup stamps, where the split
    /// tunnel excludes through net_cls.
    excluded_classid: Option<u32>,
    /// What the included cgroup's rule selects; `None` when include-only
    /// cannot run, in which case the firewall falls back to exclude mode.
    included: Option<Selected>,
    /// The split tunnel lists the processes it excludes
    /// ([`Holder::listed_excluded`]) instead of selecting them by cgroup.
    listed: bool,
    routed: AppMatcher<RouteInForce>,
}

impl Placement {
    pub fn new(
        routing: &AppRoutingSettings,
        excluded: Option<Selected>,
        included: Option<Selected>,
    ) -> Self {
        // Until a route plan is known, an app given an exit is taken to leave
        // through it.
        let routed = routing
            .effective_app_exits()
            .into_keys()
            .map(|app| (app.as_str(), RouteInForce::Elsewhere))
            .collect::<Vec<_>>();
        Self {
            split_mode: routing.split_mode,
            excluded,
            excluded_classid: None,
            included,
            listed: false,
            routed: AppMatcher::new(PathFlavor::HOST, routed),
        }
    }

    /// The routes the plan in force gives the apps with an exit, in place of
    /// the exits they were given.
    #[must_use]
    pub fn with_routes_in_force(mut self, routes: &RoutesInForce) -> Self {
        let routes = routes
            .iter()
            .map(|(app, route)| (app.as_str(), *route))
            .collect::<Vec<_>>();
        self.routed = AppMatcher::new(PathFlavor::HOST, routes);
        self
    }

    /// The split tunnel tells per process whether it excludes it (the Windows
    /// driver's list, children included; on macOS by program path): a holder
    /// is outside when it is listed.
    #[cfg(any(target_os = "macos", windows, test))]
    #[must_use]
    pub fn excluding_listed_processes(mut self) -> Self {
        self.listed = true;
        self
    }

    /// The split tunnel excludes through a net_cls v1 cgroup stamping
    /// `classid`.
    #[must_use]
    pub fn excluding_net_cls(mut self, classid: Option<u32>) -> Self {
        self.excluded_classid = classid;
        self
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
        let include_only = match (&placement.split_mode, &placement.included) {
            (SplitMode::IncludeOnly, Some(included)) => Some(included),
            _ => None,
        };
        let outside = match include_only {
            Some(included) => holder.cgroup.as_ref().map(|cgroup| {
                (!included.takes_in(cgroup)).then(|| HeldOutside::NotIncluded { app: app() })
            }),
            None if placement.listed => holder
                .listed_excluded
                .map(|listed| listed.then(|| HeldOutside::Excluded { app: app() })),
            // The excluded cgroup's rules are installed in every other mode,
            // Off included, and in the exclude mode include-only falls back to
            // when it cannot run, in whichever mechanism the split tunnel uses.
            None => match (&placement.excluded, placement.excluded_classid) {
                (Some(excluded), _) => holder.cgroup.as_ref().map(|cgroup| {
                    excluded
                        .takes_in(cgroup)
                        .then(|| HeldOutside::Excluded { app: app() })
                }),
                (None, Some(classid)) => holder.net_cls_classid.map(|stamped| {
                    (stamped == classid).then(|| HeldOutside::Excluded { app: app() })
                }),
                (None, None) => None,
            },
        };
        match outside {
            Some(Some(held)) => return Verdict::Outside(held),
            Some(None) => {}
            None => untold = true,
        }
        match placement
            .routed
            .lookup(program_of(&holder.executable).as_os_str())
        {
            Some(RouteInForce::Elsewhere) => {
                return Verdict::Outside(HeldOutside::Routed { app: app() });
            }
            Some(RouteInForce::Blocked) => {
                return Verdict::Outside(HeldOutside::RoutedUnavailable { app: app() });
            }
            Some(RouteInForce::Main) | None => {}
        }
    }
    if untold {
        Verdict::Untold
    } else {
        Verdict::Inside
    }
}

/// Judges every query from a socket table the host reads whole (macOS,
/// Windows): `receivers` names the processes that receive on a port (`true`
/// for TCP), `executable` the program a process runs, and `listed_excluded`
/// whether the split tunnel lists the process, running that program, as
/// excluded. A holder whose program
/// cannot be read makes its rule untold, never "nobody".
#[cfg(any(target_os = "macos", windows, test))]
pub fn table_forward_judge(
    placement: &Placement,
    receivers: impl Fn(bool, u16) -> Vec<u32>,
    executable: impl FnMut(u32) -> Option<PathBuf>,
    listed_excluded: impl Fn(u32, &Path) -> Option<bool>,
    queries: &[PortQuery],
) -> Vec<Verdict> {
    let mut executable = executable;
    queries
        .iter()
        .map(|query| {
            let mut pids = Vec::new();
            if query.tcp {
                pids.extend(receivers(true, query.port));
            }
            if query.udp {
                pids.extend(receivers(false, query.port));
            }
            pids.sort_unstable();
            pids.dedup();
            let mut holders = Vec::with_capacity(pids.len());
            for pid in pids {
                let Some(program) = executable(pid) else {
                    return Verdict::Untold;
                };
                let listed = listed_excluded(pid, &program);
                holders.push(Holder {
                    executable: program,
                    cgroup: None,
                    net_cls_classid: None,
                    listed_excluded: listed,
                });
            }
            judge(&holders, placement)
        })
        .collect()
}

/// Whether the split tunnel excludes a process running `executable`, where it
/// selects by program path (macOS). A program under a listed app is excluded;
/// any other is untold, since the child of an excluded app is excluded too.
/// With split tunnelling off nothing is excluded; include-only is not judged.
#[cfg(any(target_os = "macos", test))]
pub fn listed_by_path(routing: &AppRoutingSettings, executable: &Path) -> Option<bool> {
    match routing.split_mode {
        SplitMode::Off => Some(false),
        SplitMode::IncludeOnly => None,
        SplitMode::Exclude => routing
            .effective_excluded_apps()
            .into_iter()
            .any(|app| program_of(executable).starts_with(Path::new(app.as_str())))
            .then_some(true),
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

/// The class id of the net_cls v1 cgroup a `/proc/<pid>/cgroup` file names,
/// read from that cgroup's `net_cls.classid` under the hierarchy's mount
/// `root`. `None` without a net_cls line, or for a path that climbs out of
/// `root` or whose class id cannot be read.
fn net_cls_classid(root: &Path, content: &str) -> Option<u32> {
    let path = content.lines().find_map(|line| {
        let mut fields = line.splitn(3, ':');
        let _hierarchy = fields.next()?;
        let controllers = fields.next()?;
        let path = fields.next()?;
        controllers
            .split(',')
            .any(|controller| controller == "net_cls")
            .then_some(path)
    })?;
    let relative = Path::new(path.trim_start_matches('/'));
    if relative
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    std::fs::read_to_string(root.join(relative).join("net_cls.classid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// What the firewall's level-1 match on the cgroup2 directory `dir` selects.
/// Only the hierarchy's root lacks `cgroup.type`: a parent that has one is not
/// the root, so `dir` is deeper than level 1. `None` for a name that is not
/// UTF-8.
fn selected(dir: &Path) -> Option<Selected> {
    let parent = dir.parent()?;
    if parent.join("cgroup.type").exists() {
        return Some(Selected::Nothing);
    }
    Some(Selected::Cgroup(dir.file_name()?.to_str()?.to_owned()))
}

/// Judges every query in one pass: the four socket tables read once, and one
/// walk of the processes' descriptors. Run it off the async runtime.
#[cfg(target_os = "linux")]
pub fn linux_forward_judge(
    routing: &AppRoutingSettings,
    routes: &RoutesInForce,
    excluded: Option<&Path>,
    included: Option<&Path>,
    net_cls: Option<&NetClsExclusion>,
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
            let cgroups = std::fs::read_to_string(through.join("cgroup")).ok();
            let cgroup = cgroups.as_deref().and_then(top_level_cgroup);
            let net_cls_classid = net_cls
                .zip(cgroups.as_deref())
                .and_then(|(net_cls, content)| net_cls_classid(&net_cls.root, content));
            for key in held {
                holders.entry(key).or_default().push(Holder {
                    executable: executable.clone(),
                    cgroup: cgroup.clone(),
                    net_cls_classid,
                    listed_excluded: None,
                });
            }
        }
    }
    let placement = Placement::new(
        routing,
        excluded.and_then(selected),
        included.and_then(selected),
    )
    .with_routes_in_force(routes)
    .excluding_net_cls(net_cls.map(|net_cls| net_cls.classid));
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
    #[cfg(not(windows))]
    const OTHER_PROGRAM: &str = "/opt/other/tool";
    #[cfg(windows)]
    const OTHER_PROGRAM: &str = r"C:\Tools\tool.exe";

    const EXCLUDED: &str = "warren-vpn-exclusions";
    const INCLUDED: &str = "warren-vpn-inclusions";

    fn holder_in(cgroup: Option<&str>) -> Holder {
        Holder {
            executable: PathBuf::from(PROGRAM),
            cgroup: cgroup.map(str::to_owned),
            net_cls_classid: None,
            listed_excluded: None,
        }
    }

    /// The split tunnel's net_cls v1 class id, as the product stamps it.
    const CLASSID: u32 = 0x4d9f_5d67;

    /// A holder whose net_cls cgroup stamps `classid`, in a cgroup2 that
    /// says nothing (a build without the `cgroup2` feature excludes nothing
    /// there).
    fn holder_stamped(classid: Option<u32>) -> Holder {
        Holder {
            net_cls_classid: classid,
            ..holder_in(Some("user.slice"))
        }
    }

    /// The placement of a build that excludes through net_cls v1: no excluded
    /// cgroup2, the included one only where include-only runs.
    fn net_cls_placement(split_mode: SplitMode, include_only_runs: bool) -> Placement {
        Placement::new(
            &mode(split_mode),
            None,
            include_only_runs.then(|| Selected::Cgroup(INCLUDED.to_owned())),
        )
        .excluding_net_cls(Some(CLASSID))
    }

    /// The build the repo ships excludes through net_cls v1: a holder whose
    /// cgroup carries the split tunnel's class id is outside the tunnel in
    /// exclude mode and Off, any other class id is inside, and one whose class
    /// id cannot be read is untold.
    #[test]
    fn with_net_cls_exclusion_a_holder_stamped_with_its_class_id_is_outside() {
        for split_mode in [SplitMode::Exclude, SplitMode::Off] {
            let placement = net_cls_placement(split_mode, true);
            assert_eq!(
                judge(&[holder_stamped(Some(CLASSID))], &placement),
                excluded()
            );
            assert_eq!(
                judge(&[holder_stamped(Some(0))], &placement),
                Verdict::Inside
            );
            assert_eq!(judge(&[holder_stamped(None)], &placement), Verdict::Untold);
        }
        // Include-only that cannot run falls back to exclude mode, net_cls's.
        let fallback = net_cls_placement(SplitMode::IncludeOnly, false);
        assert_eq!(
            judge(&[holder_stamped(Some(CLASSID))], &fallback),
            excluded()
        );
        // Include-only is cgroup2 whatever the build: the class id plays no part.
        let include_only = net_cls_placement(SplitMode::IncludeOnly, true);
        assert_eq!(
            judge(&[holder_stamped(Some(CLASSID))], &include_only),
            Verdict::Outside(HeldOutside::NotIncluded {
                app: NAME.to_owned()
            })
        );
    }

    /// A process's net_cls class id is read from the cgroup its
    /// `/proc/<pid>/cgroup` names in the net_cls hierarchy, under the
    /// hierarchy's mount, the way the kernel stamps it on the packets.
    #[test]
    fn the_class_id_is_read_from_the_net_cls_cgroup_a_process_names() {
        let root = std::env::temp_dir().join(format!("net-cls-{}", std::process::id()));
        let excluded = root.join(EXCLUDED);
        let child = excluded.join("session-1");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(root.join("net_cls.classid"), "0\n").unwrap();
        std::fs::write(excluded.join("net_cls.classid"), format!("{CLASSID}\n")).unwrap();
        // A child created under the excluded cgroup inherits its class id.
        std::fs::write(child.join("net_cls.classid"), format!("{CLASSID}\n")).unwrap();
        let proc_cgroup = |net_cls: &str| {
            format!("12:pids:/user.slice\n7:net_cls,net_prio:{net_cls}\n0::/user.slice/x.scope\n")
        };

        let excluded_id = net_cls_classid(&root, &proc_cgroup(&format!("/{EXCLUDED}")));
        let child_id = net_cls_classid(&root, &proc_cgroup(&format!("/{EXCLUDED}/session-1")));
        let root_id = net_cls_classid(&root, &proc_cgroup("/"));
        let climbing = net_cls_classid(&root, &proc_cgroup("/../etc"));
        let unified_only = net_cls_classid(&root, "0::/user.slice\n");
        std::fs::remove_dir_all(&root).unwrap();

        assert_eq!(excluded_id, Some(CLASSID));
        assert_eq!(child_id, Some(CLASSID));
        assert_eq!(root_id, Some(0));
        assert_eq!(climbing, None, "a path out of the hierarchy is not read");
        assert_eq!(unified_only, None, "no net_cls hierarchy, no class id");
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

    fn cgroup(name: &str) -> Option<Selected> {
        Some(Selected::Cgroup(name.to_owned()))
    }

    fn placement(split_mode: SplitMode, include_only_runs: bool) -> Placement {
        Placement::new(
            &mode(split_mode),
            cgroup(EXCLUDED),
            include_only_runs.then(|| Selected::Cgroup(INCLUDED.to_owned())),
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

    /// The placement of a host whose split tunnel lists the processes it
    /// excludes (Windows), in `split_mode`.
    fn listed_placement(split_mode: SplitMode) -> Placement {
        Placement::new(&mode(split_mode), None, None).excluding_listed_processes()
    }

    fn holder_listed(listed: Option<bool>) -> Holder {
        Holder {
            listed_excluded: listed,
            ..holder_in(None)
        }
    }

    /// Where the split tunnel names the processes it excludes (the Windows
    /// driver, children included), a holder it names is outside, one it does
    /// not name is inside, and one whose standing could not be read is untold.
    #[test]
    fn a_holder_the_split_tunnel_lists_as_excluded_is_outside() {
        let placement = listed_placement(SplitMode::Exclude);

        assert_eq!(judge(&[holder_listed(Some(true))], &placement), excluded());
        assert_eq!(
            judge(&[holder_listed(Some(false))], &placement),
            Verdict::Inside
        );
        assert_eq!(judge(&[holder_listed(None)], &placement), Verdict::Untold);
    }

    /// Where the split tunnel selects by program path (macOS: a process is
    /// excluded when its program lies under a listed app, an app bundle
    /// included, and its children inherit that), a holder running a listed
    /// program is excluded; any other is untold, since it may be the child of
    /// an excluded app. With split tunnelling off nothing is excluded, and
    /// include-only is not judged.
    #[test]
    fn a_holder_running_an_excluded_program_is_listed_by_its_path() {
        let mut exclude = mode(SplitMode::Exclude);
        exclude.excluded_apps.insert(app());
        let bundle_program = Path::new(PROGRAM)
            .parent()
            .expect("the program has a directory")
            .join("helper");
        let mut bundle = mode(SplitMode::Exclude);
        bundle.excluded_apps.insert(
            AppId::parse(
                Path::new(PROGRAM)
                    .parent()
                    .expect("a directory")
                    .to_str()
                    .unwrap(),
            )
            .unwrap(),
        );
        let other = Path::new(OTHER_PROGRAM);

        assert_eq!(listed_by_path(&exclude, Path::new(PROGRAM)), Some(true));
        assert_eq!(listed_by_path(&bundle, &bundle_program), Some(true));
        assert_eq!(listed_by_path(&exclude, other), None);
        assert_eq!(
            listed_by_path(&mode(SplitMode::Off), Path::new(PROGRAM)),
            Some(false)
        );
        assert_eq!(
            listed_by_path(&mode(SplitMode::IncludeOnly), Path::new(PROGRAM)),
            None
        );
    }

    /// Queries judged from a socket table read whole (macOS, Windows): the
    /// processes that receive on each port, their programs, and whether the
    /// split tunnel lists them.
    #[test]
    fn a_table_judge_reads_the_receivers_of_each_port_and_their_standing() {
        const LISTED: u32 = 101;
        const PLAIN: u32 = 102;
        const UNREADABLE: u32 = 103;
        let receivers = |tcp: bool, port: u16| match (tcp, port) {
            (true, 4000) => vec![LISTED],
            (false, 4001) => vec![PLAIN],
            (true, 4002) => vec![UNREADABLE],
            _ => vec![],
        };
        let executable = |pid: u32| (pid != UNREADABLE).then(|| PathBuf::from(PROGRAM));
        let listed = |pid: u32, _: &Path| Some(pid == LISTED);
        let query = |port: u16| PortQuery {
            port,
            tcp: true,
            udp: true,
        };

        let verdicts = table_forward_judge(
            &listed_placement(SplitMode::Exclude),
            receivers,
            executable,
            listed,
            &[query(4000), query(4001), query(4002), query(4003)],
        );

        assert_eq!(
            verdicts,
            vec![
                excluded(),
                Verdict::Inside,
                Verdict::Untold,
                Verdict::Inside
            ],
            "listed, unlisted, a holder whose program cannot be read, nobody"
        );
    }

    /// A rule for one protocol is judged by the receivers of that protocol
    /// alone.
    #[test]
    fn a_table_judge_asks_only_the_protocols_the_rule_forwards() {
        let receivers = |tcp: bool, _port: u16| if tcp { vec![7] } else { vec![] };
        let udp_only = PortQuery {
            port: 4000,
            tcp: false,
            udp: true,
        };

        let verdicts = table_forward_judge(
            &listed_placement(SplitMode::Exclude),
            receivers,
            |_| Some(PathBuf::from(PROGRAM)),
            |_, _| Some(true),
            &[udp_only],
        );

        assert_eq!(verdicts, vec![Verdict::Inside]);
    }

    #[test]
    fn a_holder_in_the_excluded_cgroup_is_outside_whatever_the_list_and_the_mode() {
        let mut listed = mode(SplitMode::Exclude);
        listed.excluded_apps.insert(app());
        let exclude = Placement::new(&listed, cgroup(EXCLUDED), None);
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
    fn include_only_that_cannot_run_judges_as_the_exclude_mode_it_falls_back_to() {
        let placement = placement(SplitMode::IncludeOnly, false);
        assert_eq!(
            judge(&[holder_in(Some("user.slice"))], &placement),
            Verdict::Inside
        );
        assert_eq!(judge(&[holder_in(Some(EXCLUDED))], &placement), excluded());
    }

    #[test]
    fn a_cgroup_below_level_one_selects_no_holder() {
        // The firewall matches level 1 of the whole hierarchy: the excluded
        // cgroup under a non-root cgroup takes no process out, even one in a
        // top-level cgroup of the same name.
        let deeper = Placement::new(&mode(SplitMode::Exclude), Some(Selected::Nothing), None);
        assert_eq!(
            judge(&[holder_in(Some(EXCLUDED))], &deeper),
            Verdict::Inside
        );
        let include_only = Placement::new(
            &mode(SplitMode::IncludeOnly),
            cgroup(EXCLUDED),
            Some(Selected::Nothing),
        );
        assert_eq!(
            judge(&[holder_in(Some(INCLUDED))], &include_only),
            Verdict::Outside(HeldOutside::NotIncluded {
                app: NAME.to_owned()
            })
        );
    }

    #[test]
    fn a_cgroup_is_at_level_one_only_under_the_hierarchy_root() {
        let root = std::env::temp_dir().join(format!(
            "warren-forward-holder-{}-{}",
            std::process::id(),
            line!()
        ));
        let nested = root.join("user.slice");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("cgroup.type"), "domain\n").unwrap();

        let top = selected(&root.join(EXCLUDED));
        let deeper = selected(&nested.join(EXCLUDED));
        std::fs::remove_file(nested.join("cgroup.type")).unwrap();
        std::fs::remove_dir(&nested).unwrap();
        std::fs::remove_dir(&root).unwrap();

        assert_eq!(top, cgroup(EXCLUDED));
        assert_eq!(deeper, Some(Selected::Nothing));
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
        let placement = Placement::new(&routing, None, cgroup(INCLUDED));
        assert_eq!(judge(&[holder_in(Some(INCLUDED))], &placement), routed());

        routing.app_exits_enabled = false;
        let placement = Placement::new(&routing, None, cgroup(INCLUDED));
        assert_eq!(
            judge(&[holder_in(Some(INCLUDED))], &placement),
            Verdict::Inside
        );
    }

    /// The notice follows the route in force, not the exit configured: an app
    /// whose exit has no server is blocked (its traffic never falls back to
    /// the main session), and one whose exit the main connection matches
    /// answers through the main session like any other.
    #[test]
    fn a_routed_holder_is_judged_by_the_route_in_force() {
        let mut routing = mode(SplitMode::Off);
        routing.app_exits_enabled = true;
        routing
            .app_exits
            .insert(app(), ExitChoice::new("fi", None).unwrap());
        let in_force = |route| {
            Placement::new(&routing, cgroup(EXCLUDED), None)
                .with_routes_in_force(&vec![(app(), route)])
        };
        let holder = || [holder_in(Some("user.slice"))];

        assert_eq!(
            judge(&holder(), &in_force(RouteInForce::Blocked)),
            Verdict::Outside(HeldOutside::RoutedUnavailable {
                app: NAME.to_owned()
            })
        );
        assert_eq!(
            judge(&holder(), &in_force(RouteInForce::Elsewhere)),
            routed()
        );
        assert_eq!(
            judge(&holder(), &in_force(RouteInForce::Main)),
            Verdict::Inside
        );
        // An app the plan gives no route to (exits turned off since) is not
        // routed.
        let unplanned =
            Placement::new(&routing, cgroup(EXCLUDED), None).with_routes_in_force(&Vec::new());
        assert_eq!(judge(&holder(), &unplanned), Verdict::Inside);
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

        /// This process routed through its own exit by the plan in force.
        fn routed_self() -> RoutesInForce {
            let me = std::env::current_exe().unwrap();
            vec![(
                AppId::parse(me.to_str().unwrap()).unwrap(),
                RouteInForce::Elsewhere,
            )]
        }

        fn my_name() -> String {
            display_name(&std::env::current_exe().unwrap())
        }

        /// The cgroup2 directory this test process runs in, as the split
        /// tunnel hands its own cgroup's directory in. `None` where this
        /// process sits at the root of its cgroup namespace (`0::/`, a
        /// container with a namespace of its own) or where `/sys/fs/cgroup`
        /// is not the hierarchy's root: no level-1 cgroup of it to test with.
        fn my_cgroup_dir() -> Option<PathBuf> {
            let name = top_level_cgroup(&std::fs::read_to_string("/proc/self/cgroup").ok()?)?;
            let root = Path::new("/sys/fs/cgroup");
            if root.join("cgroup.type").exists() {
                return None;
            }
            Some(root.join(name))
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
                &routed_self(),
                None,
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
                &routed_self(),
                None,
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
            let Some(mine) = my_cgroup_dir() else {
                eprintln!("skipped: no level-1 cgroup2 to run in");
                return;
            };
            let other = PathBuf::from("/sys/fs/cgroup/warren-vpn-test-elsewhere");
            let judged = |split_mode, excluded: Option<&Path>, included: Option<&Path>| {
                linux_forward_judge(
                    &mode(split_mode),
                    &Vec::new(),
                    excluded,
                    included,
                    None,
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
