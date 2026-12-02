//! Whether a port-forward rule's internal port is held by an application
//! that cannot answer on it: one excluded from the tunnel (its answers are
//! dropped, by the firewall on Linux and by the split tunnel on macOS) or one
//! routed to another exit (its answer leaves from that exit's address, or is
//! reset). The user is told, since the forward then works for nobody.
//!
//! Told only where the host says who holds the port: Linux, from `/proc`.
//! Elsewhere the answer is absent, never guessed. Judged when a mapping is
//! granted or renewed, when the status is read, and when the split tunnel or
//! app routing settings change: never on a timer of its own.

// Only Linux reads who holds a port today; the judgement compiles everywhere
// so its tests run everywhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};

use mullvad_types::app_routing::{AppRoutingSettings, SplitMode};
use talpid_app_routing::app::{AppMatcher, PathFlavor};

/// Why the application holding a rule's port cannot answer on it, with the
/// application's name, shown to the local user only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldOutside {
    /// Excluded from the tunnel (or, in include-only mode, not included).
    Excluded { app: String },
    /// Routed to another exit.
    Routed { app: String },
}

/// A process holding the port: its pid and executable.
#[derive(Debug, Clone)]
pub struct Holder {
    pub pid: u32,
    pub executable: PathBuf,
}

/// What decides where a process's traffic goes.
pub struct Placement<'a> {
    /// Processes placed outside the tunnel one by one.
    pub excluded_pids: &'a [u32],
    pub app_routing: &'a AppRoutingSettings,
}

fn name_of(executable: &Path) -> String {
    executable
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether one of `holders` cannot answer on the port, and why.
pub fn judge(holders: &[Holder], placement: &Placement<'_>) -> Option<HeldOutside> {
    let settings = placement.app_routing;
    let matcher = |apps: &mut dyn Iterator<Item = &str>| {
        AppMatcher::new(PathFlavor::HOST, apps.map(|app| (app, ())))
    };
    let excluded = matcher(&mut settings.excluded_apps.iter().map(|app| app.as_str()));
    let included = matcher(&mut settings.included_apps.iter().map(|app| app.as_str()));
    let routed = matcher(&mut settings.app_exits.keys().map(|app| app.as_str()));
    for holder in holders {
        let app = name_of(&holder.executable);
        let path = holder.executable.as_os_str();
        let outside = placement.excluded_pids.contains(&holder.pid)
            || match settings.split_mode {
                SplitMode::Exclude => {
                    settings.exclusions_active() && excluded.lookup(path).is_some()
                }
                SplitMode::IncludeOnly => included.lookup(path).is_none(),
                SplitMode::Off => false,
            };
        if outside {
            return Some(HeldOutside::Excluded { app });
        }
        if settings.app_exits_enabled && routed.lookup(path).is_some() {
            return Some(HeldOutside::Routed { app });
        }
    }
    None
}

/// The processes holding a socket on local `port`: a UDP socket, or a
/// listening TCP one. Read from `/proc`, as root.
#[cfg(target_os = "linux")]
pub fn holders(tcp: bool, port: u16) -> Vec<Holder> {
    let tables: &[&str] = if tcp {
        &["/proc/net/tcp", "/proc/net/tcp6"]
    } else {
        &["/proc/net/udp", "/proc/net/udp6"]
    };
    let mut inodes = std::collections::HashSet::new();
    for table in tables {
        let Ok(content) = std::fs::read_to_string(table) else {
            continue;
        };
        for line in content.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (Some(local), Some(state), Some(inode)) =
                (fields.get(1), fields.get(3), fields.get(9))
            else {
                continue;
            };
            let local_port = local
                .rsplit(':')
                .next()
                .and_then(|hex| u16::from_str_radix(hex, 16).ok());
            // 0A is TCP_LISTEN; a UDP socket has no listening state.
            if local_port == Some(port) && (!tcp || *state == "0A") {
                inodes.insert(format!("socket:[{inode}]"));
            }
        }
    }
    if inodes.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return found;
    };
    for process in processes.flatten() {
        let Some(pid) = process
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        let holds = fds.flatten().any(|fd| {
            std::fs::read_link(fd.path())
                .is_ok_and(|target| inodes.contains(target.to_string_lossy().as_ref()))
        });
        if holds && let Ok(executable) = std::fs::read_link(process.path().join("exe")) {
            found.push(Holder { pid, executable });
        }
    }
    found
}

/// No host table read here: nothing is told.
#[cfg(not(target_os = "linux"))]
pub fn holders(_tcp: bool, _port: u16) -> Vec<Holder> {
    Vec::new()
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

    fn judged(pids: &[u32], settings: &AppRoutingSettings) -> Option<HeldOutside> {
        judge(
            &[holder(42)],
            &Placement {
                excluded_pids: pids,
                app_routing: settings,
            },
        )
    }

    fn excluded() -> Option<HeldOutside> {
        Some(HeldOutside::Excluded {
            app: NAME.to_owned(),
        })
    }

    #[test]
    fn a_port_held_by_an_excluded_process_is_told() {
        assert_eq!(judged(&[42], &AppRoutingSettings::default()), excluded());
    }

    #[test]
    fn a_port_held_by_an_excluded_app_is_told() {
        let mut settings = AppRoutingSettings {
            split_mode: SplitMode::Exclude,
            ..Default::default()
        };
        settings.excluded_apps.insert(app());

        assert_eq!(judged(&[], &settings), excluded());
    }

    #[test]
    fn a_port_held_by_an_app_not_included_in_include_only_mode_is_told() {
        let mut settings = AppRoutingSettings {
            split_mode: SplitMode::IncludeOnly,
            ..Default::default()
        };

        assert_eq!(judged(&[], &settings), excluded());

        settings.included_apps.insert(app());
        assert_eq!(judged(&[], &settings), None);
    }

    #[test]
    fn a_port_held_by_an_app_routed_to_another_exit_is_told() {
        let mut settings = AppRoutingSettings {
            app_exits_enabled: true,
            ..Default::default()
        };
        settings
            .app_exits
            .insert(app(), ExitChoice::new("se", None).unwrap());

        assert_eq!(
            judged(&[], &settings),
            Some(HeldOutside::Routed {
                app: NAME.to_owned()
            })
        );
    }

    #[test]
    fn a_port_held_by_a_tunnelled_app_is_not_told() {
        assert_eq!(judged(&[], &AppRoutingSettings::default()), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_holder_of_a_bound_port_is_found_in_proc() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();

        let found = holders(false, port);

        assert!(found.iter().any(|holder| holder.pid == std::process::id()));
    }
}
