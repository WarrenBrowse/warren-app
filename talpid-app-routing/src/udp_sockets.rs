//! The host's bound UDP sockets and the processes holding them, for the
//! direct peer-to-peer decision: which process holds the sockets bound on a
//! port, what it runs, in which namespaces and as whom.
//!
//! Only Linux reads them today, from what the kernel publishes under `/proc`:
//! the bindings and each socket's owner uid from `/proc/net/udp{,6}`; for a
//! process, the file its executable is (`stat` of `/proc/<pid>/exe`, which
//! names the file the process runs whatever its mount namespace calls it),
//! its start time, effective uid, mount and network namespaces and cgroups,
//! and the sockets in the descriptor table of every one of its threads.
//! Elsewhere every read answers [`std::io::ErrorKind::Unsupported`], so the
//! feature stays off.
//!
//! Only processes running one of the asked executables have their
//! descriptors read: another user's process with half a million descriptors
//! costs one `stat`.
//!
//! Nothing here renders an address, a port, a pid, a uid or a path.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

/// One bound UDP socket, identified by its inode, with the uid it belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UdpBinding {
    pub local: SocketAddr,
    pub inode: u64,
    pub uid: u32,
}

// An address and a port tie traffic to a socket: never rendered.
impl std::fmt::Debug for UdpBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UdpBinding(..)")
    }
}

/// A file as the kernel knows it: device and inode, whatever path names it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

impl std::fmt::Debug for FileId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileId(..)")
    }
}

/// What the decision reads of one process.
#[derive(Clone, PartialEq, Eq)]
pub struct ProcessFacts {
    pub pid: u32,
    /// Clock ticks since boot at which the process started: with `pid`, a
    /// process no pid reuse can stand in for.
    pub start_time: u64,
    /// The file the process runs.
    pub exe: FileId,
    /// The path of that file as this process's mount namespace names it,
    /// which is what per-app routing matches.
    pub exe_path: PathBuf,
    pub euid: u32,
    /// Whether the process shares the caller's mount and network namespaces.
    pub own_namespaces: bool,
    /// The cgroup paths the process is in, one per hierarchy.
    pub cgroups: Vec<String>,
    /// The socket inodes in the descriptor tables of all its threads.
    pub sockets: Vec<u64>,
}

impl std::fmt::Debug for ProcessFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProcessFacts(..)")
    }
}

/// What the decision reads of the host.
pub trait HostUdp: Send {
    /// Every bound UDP socket, IPv4 and IPv6.
    fn bindings(&mut self) -> io::Result<Vec<UdpBinding>>;

    /// The file `path` names in the caller's own mount namespace.
    fn file_id(&mut self, path: &Path) -> Option<FileId>;

    /// Every process running one of `executables`, with what the decision
    /// reads of it. No other process has its descriptors read.
    fn processes_running(&mut self, executables: &HashSet<FileId>)
    -> io::Result<Vec<ProcessFacts>>;
}

/// Parses one of `/proc/net/udp` (`v6 = false`) or `/proc/net/udp6`.
/// Unreadable lines are skipped.
pub fn parse_proc_net_udp(text: &str, v6: bool) -> Vec<UdpBinding> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let local = parse_endpoint(fields.get(1)?, v6)?;
            let uid = fields.get(7)?.parse().ok()?;
            let inode = fields.get(9)?.parse().ok()?;
            Some(UdpBinding { local, inode, uid })
        })
        .collect()
}

/// `HEXADDR:HEXPORT`. The kernel prints the address as 32-bit words, each
/// the native-endian value of the network-order bytes: `to_ne_bytes` gives
/// those bytes back on any host.
fn parse_endpoint(field: &str, v6: bool) -> Option<SocketAddr> {
    let (address, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let words: Vec<u32> = (0..address.len() / 8)
        .map(|i| u32::from_str_radix(&address[i * 8..i * 8 + 8], 16))
        .collect::<Result<_, _>>()
        .ok()?;
    let ip = match (v6, words.as_slice()) {
        (false, [word]) => IpAddr::V4(Ipv4Addr::from(word.to_ne_bytes())),
        (true, [a, b, c, d]) => {
            let mut octets = [0u8; 16];
            for (chunk, word) in octets.chunks_exact_mut(4).zip([a, b, c, d]) {
                chunk.copy_from_slice(&word.to_ne_bytes());
            }
            IpAddr::V6(Ipv6Addr::from(octets))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// The socket inode a `/proc/<pid>/fd` link names, if it names one.
pub fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// The start time field of `/proc/<pid>/stat`. The command name before it
/// may hold spaces and parentheses, so fields are counted from its end.
pub fn parse_start_time(stat: &str) -> Option<u64> {
    let (_, fields) = stat.rsplit_once(')')?;
    fields.split_whitespace().nth(19)?.parse().ok()
}

/// The effective uid in `/proc/<pid>/status`.
pub fn parse_effective_uid(status: &str) -> Option<u32> {
    let line = status.lines().find(|l| l.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

/// The cgroup paths in `/proc/<pid>/cgroup`, one per hierarchy.
pub fn parse_cgroups(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.splitn(3, ':').nth(2).map(str::to_owned))
        .collect()
}

/// The host's own tables.
#[derive(Default)]
pub struct SystemUdp;

#[cfg(target_os = "linux")]
impl HostUdp for SystemUdp {
    fn bindings(&mut self) -> io::Result<Vec<UdpBinding>> {
        let mut all = parse_proc_net_udp(&std::fs::read_to_string("/proc/net/udp")?, false);
        // A host without IPv6 has no udp6 table.
        if let Ok(v6) = std::fs::read_to_string("/proc/net/udp6") {
            all.extend(parse_proc_net_udp(&v6, true));
        }
        Ok(all)
    }

    fn file_id(&mut self, path: &Path) -> Option<FileId> {
        use std::os::unix::fs::MetadataExt;
        let metadata = std::fs::metadata(path).ok()?;
        Some(FileId {
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }

    fn processes_running(
        &mut self,
        executables: &HashSet<FileId>,
    ) -> io::Result<Vec<ProcessFacts>> {
        use std::os::unix::fs::MetadataExt;
        let own_mnt = std::fs::read_link("/proc/self/ns/mnt")?;
        let own_net = std::fs::read_link("/proc/self/ns/net")?;
        let mut found = Vec::new();
        for entry in std::fs::read_dir("/proc")?.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let dir = entry.path();
            // `stat` follows the link to the file the process runs.
            let Ok(exe) = std::fs::metadata(dir.join("exe")) else {
                continue;
            };
            let exe = FileId {
                dev: exe.dev(),
                ino: exe.ino(),
            };
            if !executables.contains(&exe) {
                continue;
            }
            let facts = (|| {
                let start_time =
                    parse_start_time(&std::fs::read_to_string(dir.join("stat")).ok()?)?;
                let euid = parse_effective_uid(&std::fs::read_to_string(dir.join("status")).ok()?)?;
                let own_namespaces = std::fs::read_link(dir.join("ns/mnt")).ok()? == own_mnt
                    && std::fs::read_link(dir.join("ns/net")).ok()? == own_net;
                let exe_path = std::fs::read_link(dir.join("exe")).ok()?;
                let cgroups = parse_cgroups(&std::fs::read_to_string(dir.join("cgroup")).ok()?);
                let mut sockets = HashSet::new();
                for task in std::fs::read_dir(dir.join("task")).ok()?.flatten() {
                    let Ok(fds) = std::fs::read_dir(task.path().join("fd")) else {
                        continue;
                    };
                    for fd in fds.flatten() {
                        if let Some(inode) = std::fs::read_link(fd.path())
                            .ok()
                            .as_deref()
                            .and_then(Path::to_str)
                            .and_then(socket_inode)
                        {
                            sockets.insert(inode);
                        }
                    }
                }
                Some(ProcessFacts {
                    pid,
                    start_time,
                    exe,
                    exe_path,
                    euid,
                    own_namespaces,
                    cgroups,
                    sockets: sockets.into_iter().collect(),
                })
            })();
            // A process that ended mid-read is simply not there.
            if let Some(facts) = facts {
                found.push(facts);
            }
        }
        Ok(found)
    }
}

#[cfg(not(target_os = "linux"))]
impl HostUdp for SystemUdp {
    fn bindings(&mut self) -> io::Result<Vec<UdpBinding>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn file_id(&mut self, _path: &Path) -> Option<FileId> {
        None
    }

    fn processes_running(
        &mut self,
        _executables: &HashSet<FileId>,
    ) -> io::Result<Vec<ProcessFacts>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UDP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
  123: 00000000:B7B9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 4242 2 0000000000000000 0
  124: 0703420A:B7BA 00000000:0000 07 00000000:00000000 00:00000000 00000000  1001        0 4243 2 0000000000000000 0
  garbage
";
    const UDP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
   10: 00000000000000000000000000000000:B7B9 00000000000000000000000000000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 4244 2 0000000000000000 0
";

    #[test]
    fn the_kernel_tables_parse_to_addresses_ports_uids_and_inodes() {
        let v4 = parse_proc_net_udp(UDP, false);
        assert_eq!(v4.len(), 2, "the header and an unreadable line are skipped");
        assert_eq!(v4[0].local, "0.0.0.0:47033".parse().expect("addr"));
        assert_eq!((v4[0].inode, v4[0].uid), (4242, 1000));
        if cfg!(target_endian = "little") {
            assert_eq!(
                v4[1].local,
                "10.66.3.7:47034".parse().expect("addr"),
                "the address is the kernel's word in host order"
            );
        }
        assert_eq!(v4[1].uid, 1001);
        let v6 = parse_proc_net_udp(UDP6, true);
        assert_eq!(v6.len(), 1);
        assert_eq!(v6[0].local, "[::]:47033".parse().expect("addr"));
        assert_eq!(v6[0].inode, 4244);
    }

    #[test]
    fn only_socket_links_name_an_inode() {
        assert_eq!(socket_inode("socket:[4242]"), Some(4242));
        assert_eq!(socket_inode("pipe:[4242]"), None);
        assert_eq!(socket_inode("/dev/null"), None);
    }

    #[test]
    fn the_process_files_parse() {
        let stat = "4242 (a (strange) name) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1234 56";
        assert_eq!(parse_start_time(stat), Some(987_654));
        let status = "Name:\tsendme\nUid:\t1000\t1001\t1001\t1001\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(parse_effective_uid(status), Some(1001));
        assert_eq!(
            parse_cgroups("0::/user.slice/warren-exclusions\n4:net_cls,net_prio:/\n"),
            vec!["/user.slice/warren-exclusions".to_owned(), "/".to_owned()]
        );
    }

    #[test]
    fn nothing_identifying_is_rendered() {
        let binding = parse_proc_net_udp(UDP, false)[1];
        let rendered = format!("{binding:?}{:?}", FileId { dev: 77, ino: 4242 });
        assert!(!rendered.contains("47034") && !rendered.contains("10.66"));
        assert!(!rendered.contains("4242") && !rendered.contains("77"));
    }
}
