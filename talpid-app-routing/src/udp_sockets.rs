//! The host's bound UDP sockets and the processes holding them, for the
//! direct peer-to-peer decision: which process holds the sockets bound on a
//! port, what it runs, in which namespaces, as whom, and in which cgroup each
//! socket was created.
//!
//! Only Linux reads them today:
//!
//! - the sockets from `NETLINK_SOCK_DIAG`, one dump per address family: each
//!   socket's address, inode, owner uid, the cgroup v2 id it was created in
//!   (`INET_DIAG_CGROUP_ID`, Linux 5.7 and later) and its net_cls class id
//!   (`INET_DIAG_CLASS_ID`). That cgroup is the one the firewall's
//!   `socket cgroupv2` match reads: it stays with the socket when its process
//!   moves. A kernel that does not report it leaves it `None`, and the
//!   decision refuses such a socket;
//! - the processes of one uid alone, from `/proc`: the file each runs (`stat`
//!   of `/proc/<pid>/exe`, which names the file whatever the process's mount
//!   namespace calls it), its start time, effective uid and namespaces, and
//!   the sockets in its descriptor table, and in a thread's own table when
//!   `kcmp` says the thread does not share the group's;
//! - the ids of a cgroup v2 directory and of every cgroup below it.
//!
//! Elsewhere every read answers [`std::io::ErrorKind::Unsupported`], so the
//! feature stays off.
//!
//! Nothing here renders an address, a port, a pid, a uid or a path.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

/// One bound UDP socket.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UdpBinding {
    pub local: SocketAddr,
    pub inode: u64,
    /// The uid the socket belongs to: its creator's, fixed at creation.
    pub uid: u32,
    /// The cgroup v2 id the socket was created in, when the kernel says.
    pub cgroup: Option<u64>,
    /// The socket's net_cls class id, when the kernel says.
    pub classid: Option<u32>,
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
    /// The real uid: who started the process, whatever setuid gave it.
    pub ruid: u32,
    pub euid: u32,
    /// Whether the process shares the host's mount namespace (pid 1's) and
    /// the caller's network namespace.
    pub host_namespaces: bool,
    /// The socket inodes among those asked for that the process holds.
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
    fn sockets(&mut self) -> io::Result<Vec<UdpBinding>>;

    /// The file `path` names in the caller's own mount namespace.
    fn file_id(&mut self, path: &Path) -> Option<FileId>;

    /// Whether `path` may be listed for `owner`: it, the file it resolves
    /// to, and every directory above either exist, sit on a filesystem whose
    /// mode bits say who may change them, and can be changed only by root or
    /// by `owner`.
    fn path_check(&mut self, path: &Path, owner: u32) -> PathCheck;

    /// Every process whose effective uid is `uid`, with those of `sockets`
    /// it holds. No other process has anything but its status read.
    fn processes_of(&mut self, uid: u32, sockets: &HashSet<u64>) -> io::Result<Vec<ProcessFacts>>;

    /// The ids of the cgroup v2 directory `dir` and of every cgroup below
    /// it; empty when it does not exist.
    fn cgroup_subtree(&mut self, dir: &Path) -> HashSet<u64>;
}

/// What [`HostUdp::path_check`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathCheck {
    Listable,
    /// The path, or something along it, does not exist.
    NotFound,
    /// An account other than root and the owner may change the file or a
    /// directory above it.
    OthersMayChange,
    /// The file or a directory above it is on a filesystem whose mode bits
    /// do not say who may change it (FUSE, NFS, SMB, FAT, exFAT, NTFS).
    ForeignFilesystem,
}

/// Whether the filesystem with this `statfs` magic keeps the owner and mode
/// bits the kernel enforces: local filesystems only. A FUSE, network or FAT
/// mount can show the owner's uid while another account changes the file.
pub fn filesystem_keeps_modes(magic: u64) -> bool {
    const LOCAL: [u64; 13] = [
        0xEF53,      // ext2, ext3, ext4
        0x5846_5342, // xfs
        0x9123_683E, // btrfs
        0xF2F5_2010, // f2fs
        0x2FC1_2FC1, // zfs
        0xCA45_1A4E, // bcachefs
        0x3153_464A, // jfs
        0x0102_1994, // tmpfs
        0x8584_58F6, // ramfs
        0x7371_7368, // squashfs
        0xE0F5_E1E2, // erofs
        0x794C_7630, // overlayfs
        0x5265_4973, // reiserfs
    ];
    LOCAL.contains(&magic)
}

/// Whether the kernel reported the cgroup of the socket with `inode`, among
/// the sockets of one dump; `None` when the dump does not hold it.
pub fn cgroup_reported(sockets: &[UdpBinding], inode: u64) -> Option<bool> {
    sockets
        .iter()
        .find(|socket| socket.inode == inode)
        .map(|socket| socket.cgroup.is_some())
}

/// Whether a file or directory with this owner and mode can be changed only
/// by root or by `owner`.
pub fn only_root_or_owner(uid: u32, mode: u32, owner: u32) -> bool {
    (uid == 0 || uid == owner) && mode & 0o022 == 0
}

/// The start time field of `/proc/<pid>/stat`. The command name before it
/// may hold spaces and parentheses, so fields are counted from its end.
pub fn parse_start_time(stat: &str) -> Option<u64> {
    let (_, fields) = stat.rsplit_once(')')?;
    fields.split_whitespace().nth(19)?.parse().ok()
}

/// The real and effective uids in `/proc/<pid>/status`.
pub fn parse_uids(status: &str) -> Option<(u32, u32)> {
    let line = status.lines().find(|l| l.starts_with("Uid:"))?;
    let mut ids = line.split_whitespace().skip(1).map(str::parse::<u32>);
    Some((ids.next()?.ok()?, ids.next()?.ok()?))
}

/// The socket inode a `/proc/<pid>/fd` link names, if it names one.
pub fn socket_inode(link: &str) -> Option<u64> {
    link.strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

/// `NETLINK_SOCK_DIAG`, as the kernel's headers define it.
pub mod sock_diag {
    use super::*;

    pub const NLMSG_HDR_LEN: usize = 16;
    pub const NLMSG_ERROR: u16 = 2;
    pub const NLMSG_DONE: u16 = 3;
    pub const SOCK_DIAG_BY_FAMILY: u16 = 20;
    pub const NLM_F_REQUEST: u16 = 1;
    pub const NLM_F_DUMP: u16 = 0x300;
    pub const AF_INET: u8 = 2;
    pub const AF_INET6: u8 = 10;
    pub const IPPROTO_UDP: u8 = 17;
    /// `struct inet_diag_req_v2`.
    pub const REQUEST_LEN: usize = 56;
    /// `struct inet_diag_msg`.
    pub const MSG_LEN: usize = 72;
    pub const INET_DIAG_TCLASS: u16 = 6;
    pub const INET_DIAG_CLASS_ID: u16 = 17;
    pub const INET_DIAG_CGROUP_ID: u16 = 21;
    /// `enum sknetlink_groups`: the destroy events of UDP sockets.
    pub const SKNLGRP_INET_UDP_DESTROY: u32 = 2;
    pub const SKNLGRP_INET6_UDP_DESTROY: u32 = 4;

    /// A dump request for every UDP socket of `family`. Asking for the
    /// traffic class extension is what makes the kernel add the class id.
    pub fn request(family: u8, sequence: u32) -> [u8; NLMSG_HDR_LEN + REQUEST_LEN] {
        let mut request = [0u8; NLMSG_HDR_LEN + REQUEST_LEN];
        let len = u32::try_from(request.len()).unwrap_or(u32::MAX);
        request[0..4].copy_from_slice(&len.to_ne_bytes());
        request[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        request[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_DUMP).to_ne_bytes());
        request[8..12].copy_from_slice(&sequence.to_ne_bytes());
        let body = &mut request[NLMSG_HDR_LEN..];
        body[0] = family;
        body[1] = IPPROTO_UDP;
        body[2] = 1 << (INET_DIAG_TCLASS - 1);
        body[4..8].copy_from_slice(&u32::MAX.to_ne_bytes());
        request
    }

    /// What one read of a dump answer held.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub struct Part {
        pub sockets: Vec<UdpBinding>,
        /// The dump ended.
        pub done: bool,
        /// The kernel refused the request with this errno.
        pub error: Option<i32>,
    }

    /// The sockets in one buffer of a dump answer. A malformed message ends
    /// the buffer.
    pub fn parse(buf: &[u8]) -> Part {
        let mut part = Part::default();
        let mut at = 0;
        while at + NLMSG_HDR_LEN <= buf.len() {
            let header = &buf[at..];
            let len = u32::from_ne_bytes([header[0], header[1], header[2], header[3]]) as usize;
            let kind = u16::from_ne_bytes([header[4], header[5]]);
            if len < NLMSG_HDR_LEN || at + len > buf.len() {
                break;
            }
            let payload = &buf[at + NLMSG_HDR_LEN..at + len];
            match kind {
                NLMSG_DONE => part.done = true,
                NLMSG_ERROR => {
                    let errno = payload
                        .get(0..4)
                        .map(|b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
                        .unwrap_or(-1);
                    if errno != 0 {
                        part.error = Some(-errno);
                    }
                    part.done = true;
                }
                SOCK_DIAG_BY_FAMILY => {
                    if let Some(socket) = parse_message(payload) {
                        part.sockets.push(socket);
                    }
                }
                _ => {}
            }
            at += (len + 3) & !3;
        }
        part
    }

    fn parse_message(msg: &[u8]) -> Option<UdpBinding> {
        if msg.len() < MSG_LEN {
            return None;
        }
        let family = msg[0];
        let port = u16::from_be_bytes([msg[4], msg[5]]);
        let ip = match family {
            AF_INET => IpAddr::V4(Ipv4Addr::new(msg[8], msg[9], msg[10], msg[11])),
            AF_INET6 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&msg[8..24]);
                IpAddr::V6(Ipv6Addr::from(octets))
            }
            _ => return None,
        };
        let uid = u32::from_ne_bytes([msg[64], msg[65], msg[66], msg[67]]);
        let inode = u32::from_ne_bytes([msg[68], msg[69], msg[70], msg[71]]);
        let mut binding = UdpBinding {
            local: SocketAddr::new(ip, port),
            inode: u64::from(inode),
            uid,
            cgroup: None,
            classid: None,
        };
        let mut at = MSG_LEN;
        while at + 4 <= msg.len() {
            let len = usize::from(u16::from_ne_bytes([msg[at], msg[at + 1]]));
            let kind = u16::from_ne_bytes([msg[at + 2], msg[at + 3]]);
            if len < 4 || at + len > msg.len() {
                break;
            }
            let value = &msg[at + 4..at + len];
            match (kind, value.len()) {
                (INET_DIAG_CGROUP_ID, 8) => {
                    let mut bytes = [0u8; 8];
                    bytes.copy_from_slice(value);
                    binding.cgroup = Some(u64::from_ne_bytes(bytes));
                }
                (INET_DIAG_CLASS_ID, 4) => {
                    binding.classid =
                        Some(u32::from_ne_bytes([value[0], value[1], value[2], value[3]]));
                }
                _ => {}
            }
            at += (len + 3) & !3;
        }
        Some(binding)
    }
}

/// The host's own tables.
#[derive(Default)]
pub struct SystemUdp;

/// Whether this kernel reports the cgroup a socket was created in
/// (`INET_DIAG_CGROUP_ID`, Linux 5.7 with `CONFIG_SOCK_CGROUP_DATA`): `None`
/// when it cannot be told, and everywhere but Linux.
pub fn kernel_reports_socket_cgroups() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        linux::reports_socket_cgroups()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// What the kernel said of a UDP socket it destroyed.
#[derive(Debug)]
pub enum Closed {
    /// A socket gone. Its port names it; its inode may already read 0.
    Socket(UdpBinding),
    /// The kernel dropped events: any socket may have closed meanwhile.
    Lost,
}

/// The kernel's UDP socket destroy events (`SKNLGRP_INET_UDP_DESTROY` and its
/// IPv6 twin), IPv4 and IPv6.
pub struct DestroyEvents {
    #[cfg(target_os = "linux")]
    socket: std::os::fd::OwnedFd,
}

impl DestroyEvents {
    /// Subscribes to the events. Fails where the platform has none, or when
    /// the kernel refuses the subscription.
    pub fn subscribe() -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                socket: linux::subscribe_destroyed()?,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// The events that arrive within `timeout`, at most `max` messages read,
    /// of which only those `keep` lets through are held; one [`Closed::Lost`]
    /// when the kernel dropped some. Empty when none arrived.
    pub fn wait(
        &mut self,
        timeout: std::time::Duration,
        max: usize,
        keep: &mut dyn FnMut(&UdpBinding) -> bool,
    ) -> io::Result<Vec<Closed>> {
        #[cfg(target_os = "linux")]
        {
            linux::wait_destroyed(&self.socket, timeout, max, keep)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (timeout, max, keep);
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    pub(super) fn dump(family: u8, sequence: u32) -> io::Result<Vec<UdpBinding>> {
        // SAFETY: plain socket(2); the descriptor is owned below.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                libc::NETLINK_SOCK_DIAG,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by socket(2) and is not used elsewhere.
        let socket = unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
        let raw = std::os::fd::AsRawFd::as_raw_fd(&socket);
        let request = sock_diag::request(family, sequence);
        loop {
            // SAFETY: `request` outlives the call; the kernel reads its length.
            let sent = unsafe { libc::send(raw, request.as_ptr().cast(), request.len(), 0) };
            if sent >= 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        let mut sockets = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            // SAFETY: the kernel writes at most `buf.len()` bytes into `buf`.
            let read = unsafe { libc::recv(raw, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if read < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            let part = sock_diag::parse(&buf[..read as usize]);
            if let Some(errno) = part.error {
                return Err(io::Error::from_raw_os_error(errno));
            }
            sockets.extend(part.sockets);
            if part.done || read == 0 {
                return Ok(sockets);
            }
        }
    }

    pub(super) fn socket_inodes(dir: &Path, wanted: &HashSet<u64>, into: &mut HashSet<u64>) {
        let Ok(fds) = std::fs::read_dir(dir) else {
            return;
        };
        for fd in fds.flatten() {
            if let Some(inode) = std::fs::read_link(fd.path())
                .ok()
                .as_deref()
                .and_then(Path::to_str)
                .and_then(socket_inode)
                && wanted.contains(&inode)
            {
                into.insert(inode);
            }
        }
    }

    /// Whether thread `tid` of `pid` has a descriptor table of its own.
    pub(super) fn own_table(pid: u32, tid: u32) -> bool {
        const KCMP_FILES: libc::c_long = 2;
        // SAFETY: kcmp(2) compares two tasks' file tables; no memory is passed.
        let same = unsafe {
            libc::syscall(
                libc::SYS_kcmp,
                libc::c_long::from(pid as i32),
                libc::c_long::from(tid as i32),
                KCMP_FILES,
                0 as libc::c_long,
                0 as libc::c_long,
            )
        };
        // Unknown counts as different: reading a shared table again only
        // costs time.
        same != 0
    }

    /// The `statfs` magic of the filesystem `path` is on.
    fn filesystem_magic(path: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: zeroed is a valid `statfs`; the kernel fills it.
        let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c_path` is NUL-terminated and `stats` outlives the call.
        if unsafe { libc::statfs(c_path.as_ptr(), &raw mut stats) } != 0 {
            return None;
        }
        // Every magic fits 32 bits; where `f_type` is 32 bits wide a high
        // bit sign-extends, which the mask drops.
        #[expect(
            clippy::useless_conversion,
            reason = "f_type is 32 bits wide on some targets"
        )]
        let f_type: i64 = stats.f_type.into();
        Some(u64::from_ne_bytes(f_type.to_ne_bytes()) & 0xFFFF_FFFF)
    }

    pub(super) fn path_check(path: &Path, owner: u32) -> PathCheck {
        if !path.is_absolute() {
            return PathCheck::NotFound;
        }
        let Ok(target) = std::fs::canonicalize(path) else {
            return PathCheck::NotFound;
        };
        for entry in path.ancestors().chain(target.ancestors()) {
            let Ok(metadata) = std::fs::symlink_metadata(entry) else {
                return PathCheck::NotFound;
            };
            // A symlink's own mode means nothing: who owns it, and who may
            // write the directory holding it (an ancestor, checked too), do.
            if metadata.file_type().is_symlink() {
                if metadata.uid() != 0 && metadata.uid() != owner {
                    return PathCheck::OthersMayChange;
                }
                continue;
            }
            match filesystem_magic(entry) {
                Some(magic) if filesystem_keeps_modes(magic) => {}
                Some(_) => return PathCheck::ForeignFilesystem,
                None => return PathCheck::NotFound,
            }
            if !only_root_or_owner(metadata.uid(), metadata.mode(), owner) {
                return PathCheck::OthersMayChange;
            }
        }
        PathCheck::Listable
    }

    /// Whether this kernel reports a socket's cgroup: a socket of the
    /// caller's, looked up in a dump.
    pub(super) fn reports_socket_cgroups() -> Option<bool> {
        use std::os::fd::AsRawFd;
        let probe = std::net::UdpSocket::bind("127.0.0.1:0").ok()?;
        // SAFETY: zeroed is a valid `stat`; the kernel fills it.
        let mut stats: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: the descriptor is open for the call, `stats` outlives it.
        if unsafe { libc::fstat(probe.as_raw_fd(), &raw mut stats) } != 0 {
            return None;
        }
        let sockets = dump(sock_diag::AF_INET, 3).ok()?;
        cgroup_reported(&sockets, stats.st_ino)
    }

    pub(super) fn subscribe_destroyed() -> io::Result<std::os::fd::OwnedFd> {
        // SAFETY: plain socket(2); the descriptor is owned below.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                libc::NETLINK_SOCK_DIAG,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by socket(2) and is not used elsewhere.
        let socket = unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
        let raw = std::os::fd::AsRawFd::as_raw_fd(&socket);
        for group in [
            sock_diag::SKNLGRP_INET_UDP_DESTROY,
            sock_diag::SKNLGRP_INET6_UDP_DESTROY,
        ] {
            // SAFETY: `group` outlives the call; the kernel reads 4 bytes.
            let set = unsafe {
                libc::setsockopt(
                    raw,
                    libc::SOL_NETLINK,
                    libc::NETLINK_ADD_MEMBERSHIP,
                    std::ptr::from_ref(&group).cast(),
                    4,
                )
            };
            if set != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(socket)
    }

    pub(super) fn wait_destroyed(
        socket: &std::os::fd::OwnedFd,
        timeout: std::time::Duration,
        max: usize,
        keep: &mut dyn FnMut(&UdpBinding) -> bool,
    ) -> io::Result<Vec<Closed>> {
        let raw = std::os::fd::AsRawFd::as_raw_fd(socket);
        let mut poll = libc::pollfd {
            fd: raw,
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
        // SAFETY: one valid `pollfd` that outlives the call.
        let ready = unsafe { libc::poll(&raw mut poll, 1, millis) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::Interrupted {
                Ok(Vec::new())
            } else {
                Err(error)
            };
        }
        // Only what `keep` lets through is held, and at most `max` messages
        // are read per call: a flood of closes waits in the socket, whose
        // buffer the kernel bounds, and an overflow is one `Lost`.
        let mut closed = Vec::new();
        let mut lost = false;
        let mut read_messages = 0usize;
        let mut buf = vec![0u8; 64 * 1024];
        while read_messages < max {
            // SAFETY: the kernel writes at most `buf.len()` bytes into `buf`.
            let read = unsafe { libc::recv(raw, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if read < 0 {
                let error = io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::EAGAIN) => break,
                    // The kernel dropped events: whatever closed meanwhile
                    // must be found another way.
                    Some(libc::ENOBUFS) => {
                        lost = true;
                        continue;
                    }
                    Some(libc::EINTR) => continue,
                    _ => return Err(error),
                }
            }
            let read = usize::try_from(read).unwrap_or(0);
            for socket in sock_diag::parse(&buf[..read]).sockets {
                read_messages += 1;
                if keep(&socket) {
                    closed.push(Closed::Socket(socket));
                }
            }
        }
        if lost {
            closed.push(Closed::Lost);
        }
        Ok(closed)
    }
}

#[cfg(target_os = "linux")]
impl HostUdp for SystemUdp {
    fn sockets(&mut self) -> io::Result<Vec<UdpBinding>> {
        let mut all = linux::dump(sock_diag::AF_INET, 1)?;
        all.extend(linux::dump(sock_diag::AF_INET6, 2)?);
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

    fn path_check(&mut self, path: &Path, owner: u32) -> PathCheck {
        linux::path_check(path, owner)
    }

    fn processes_of(&mut self, uid: u32, sockets: &HashSet<u64>) -> io::Result<Vec<ProcessFacts>> {
        use std::os::unix::fs::MetadataExt;
        // The daemon's unit gives it a mount namespace of its own (systemd's
        // ProtectSystem): the host's is pid 1's.
        let host_mnt = std::fs::read_link("/proc/1/ns/mnt")?;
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
            let Some((ruid, euid)) = std::fs::read_to_string(dir.join("status"))
                .ok()
                .as_deref()
                .and_then(parse_uids)
            else {
                continue;
            };
            if euid != uid {
                continue;
            }
            let facts = (|| {
                let exe = std::fs::metadata(dir.join("exe")).ok()?;
                let start_time =
                    parse_start_time(&std::fs::read_to_string(dir.join("stat")).ok()?)?;
                let host_namespaces = std::fs::read_link(dir.join("ns/mnt")).ok()? == host_mnt
                    && std::fs::read_link(dir.join("ns/net")).ok()? == own_net;
                let exe_path = std::fs::read_link(dir.join("exe")).ok()?;
                let mut held = HashSet::new();
                linux::socket_inodes(&dir.join("fd"), sockets, &mut held);
                for task in std::fs::read_dir(dir.join("task")).ok()?.flatten() {
                    let Some(tid) = task
                        .file_name()
                        .to_str()
                        .and_then(|n| n.parse::<u32>().ok())
                    else {
                        continue;
                    };
                    if tid != pid && linux::own_table(pid, tid) {
                        linux::socket_inodes(&task.path().join("fd"), sockets, &mut held);
                    }
                }
                Some(ProcessFacts {
                    pid,
                    start_time,
                    exe: FileId {
                        dev: exe.dev(),
                        ino: exe.ino(),
                    },
                    exe_path,
                    ruid,
                    euid,
                    host_namespaces,
                    sockets: held.into_iter().collect(),
                })
            })();
            // A process that ended mid-read is simply not there.
            if let Some(facts) = facts {
                found.push(facts);
            }
        }
        Ok(found)
    }

    fn cgroup_subtree(&mut self, dir: &Path) -> HashSet<u64> {
        use std::os::unix::fs::MetadataExt;
        let mut ids = HashSet::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(next) = pending.pop() {
            let Ok(metadata) = std::fs::metadata(&next) else {
                continue;
            };
            ids.insert(metadata.ino());
            if let Ok(children) = std::fs::read_dir(&next) {
                pending.extend(
                    children
                        .flatten()
                        .filter(|c| c.file_type().is_ok_and(|t| t.is_dir()))
                        .map(|c| c.path()),
                );
            }
        }
        ids
    }
}

#[cfg(not(target_os = "linux"))]
impl HostUdp for SystemUdp {
    fn sockets(&mut self) -> io::Result<Vec<UdpBinding>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn file_id(&mut self, _path: &Path) -> Option<FileId> {
        None
    }

    fn path_check(&mut self, _path: &Path, _owner: u32) -> PathCheck {
        PathCheck::NotFound
    }

    fn processes_of(
        &mut self,
        _uid: u32,
        _sockets: &HashSet<u64>,
    ) -> io::Result<Vec<ProcessFacts>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn cgroup_subtree(&mut self, _dir: &Path) -> HashSet<u64> {
        HashSet::new()
    }
}

#[cfg(test)]
mod tests {
    use super::sock_diag::*;
    use super::*;

    /// One `inet_diag_msg` answer as the kernel lays it out, with its
    /// attributes.
    fn message(
        family: u8,
        addr: &[u8],
        port: u16,
        uid: u32,
        inode: u32,
        attrs: &[(u16, Vec<u8>)],
    ) -> Vec<u8> {
        let mut msg = vec![0u8; MSG_LEN];
        msg[0] = family;
        msg[1] = 7;
        msg[4..6].copy_from_slice(&port.to_be_bytes());
        msg[8..8 + addr.len()].copy_from_slice(addr);
        msg[64..68].copy_from_slice(&uid.to_ne_bytes());
        msg[68..72].copy_from_slice(&inode.to_ne_bytes());
        for (kind, value) in attrs {
            let len = u16::try_from(4 + value.len()).expect("small");
            msg.extend_from_slice(&len.to_ne_bytes());
            msg.extend_from_slice(&kind.to_ne_bytes());
            msg.extend_from_slice(value);
            while !msg.len().is_multiple_of(4) {
                msg.push(0);
            }
        }
        let mut out = Vec::new();
        let len = u32::try_from(NLMSG_HDR_LEN + msg.len()).expect("small");
        out.extend_from_slice(&len.to_ne_bytes());
        out.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        out.extend_from_slice(&[0u8; 10]);
        out.extend_from_slice(&msg);
        out
    }

    fn done() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&20u32.to_ne_bytes());
        out.extend_from_slice(&NLMSG_DONE.to_ne_bytes());
        out.extend_from_slice(&[0u8; 14]);
        out
    }

    #[test]
    fn a_dump_answer_parses_to_sockets_with_their_cgroup_and_class() {
        let mut buf = message(
            AF_INET,
            &[0, 0, 0, 0],
            47_001,
            1000,
            4242,
            &[
                (INET_DIAG_CLASS_ID, 0x4d6c_7c6fu32.to_ne_bytes().to_vec()),
                (INET_DIAG_CGROUP_ID, 777u64.to_ne_bytes().to_vec()),
            ],
        );
        buf.extend(message(AF_INET6, &[0u8; 16], 47_001, 1000, 4243, &[]));
        buf.extend(done());

        let part = parse(&buf);
        assert!(part.done);
        assert_eq!(part.sockets.len(), 2);
        let v4 = part.sockets[0];
        assert_eq!(v4.local, "0.0.0.0:47001".parse().expect("addr"));
        assert_eq!((v4.uid, v4.inode), (1000, 4242));
        assert_eq!((v4.cgroup, v4.classid), (Some(777), Some(0x4d6c_7c6f)));
        let v6 = part.sockets[1];
        assert_eq!(v6.local, "[::]:47001".parse().expect("addr"));
        assert_eq!(
            (v6.cgroup, v6.classid),
            (None, None),
            "a kernel that does not say leaves them unknown"
        );
    }

    #[test]
    fn a_refused_dump_says_why() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&36u32.to_ne_bytes());
        buf.extend_from_slice(&NLMSG_ERROR.to_ne_bytes());
        buf.extend_from_slice(&[0u8; 10]);
        buf.extend_from_slice(&(-22i32).to_ne_bytes());
        buf.extend_from_slice(&[0u8; 16]);
        assert_eq!(parse(&buf).error, Some(22));
    }

    #[test]
    fn the_request_asks_every_udp_socket_with_the_class_id() {
        let request = request(AF_INET6, 9);
        assert_eq!(request.len(), NLMSG_HDR_LEN + REQUEST_LEN);
        assert_eq!(
            u16::from_ne_bytes([request[4], request[5]]),
            SOCK_DIAG_BY_FAMILY
        );
        assert_eq!((request[16], request[17]), (AF_INET6, IPPROTO_UDP));
        assert_eq!(request[18], 1 << (INET_DIAG_TCLASS - 1));
    }

    #[test]
    fn the_process_files_parse() {
        let stat = "4242 (a (strange) name) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 987654 1234 56";
        assert_eq!(parse_start_time(stat), Some(987_654));
        let status = "Name:\tsendme\nUid:\t1000\t1001\t1001\t1001\nGid:\t1000\t1000\t1000\t1000\n";
        assert_eq!(
            parse_uids(status),
            Some((1000, 1001)),
            "real, then effective"
        );
        assert_eq!(parse_uids("Name:\tx\nUid:\t1000\n"), None);
        assert_eq!(socket_inode("socket:[4242]"), Some(4242));
        assert_eq!(socket_inode("pipe:[4242]"), None);
    }

    #[test]
    fn only_root_or_the_owner_may_change_a_listed_file() {
        assert!(only_root_or_owner(0, 0o755, 1000));
        assert!(only_root_or_owner(1000, 0o700, 1000));
        assert!(
            !only_root_or_owner(1001, 0o755, 1000),
            "another account's file"
        );
        assert!(!only_root_or_owner(0, 0o775, 1000), "group-writable");
        assert!(
            !only_root_or_owner(0, 0o1777, 1000),
            "world-writable, sticky or not"
        );
    }

    // The filesystems whose mode bits are the kernel's word on who may write,
    // and some whose bits are not: FUSE, NFS, SMB, FAT, exFAT, NTFS.
    #[test]
    fn only_local_filesystems_vouch_for_their_mode_bits() {
        for (name, magic) in [
            ("ext4", 0xEF53),
            ("xfs", 0x5846_5342),
            ("btrfs", 0x9123_683E),
            ("tmpfs", 0x0102_1994),
            ("squashfs", 0x7371_7368),
            ("overlayfs", 0x794C_7630),
        ] {
            assert!(filesystem_keeps_modes(magic), "{name}");
        }
        for (name, magic) in [
            ("fuse", 0x6573_5546),
            ("nfs", 0x6969),
            ("smb2", 0xFE53_4D42),
            ("cifs", 0xFF53_4D42),
            ("vfat", 0x4d44),
            ("exfat", 0x2011_BAB0),
            ("ntfs3", 0x7366_746e),
            ("9p", 0x0102_1997),
        ] {
            assert!(!filesystem_keeps_modes(magic), "{name}");
        }
    }

    // A kernel before 5.7 sends no cgroup id: the probe socket, found in the
    // dump by its inode, says whether this one does.
    #[test]
    fn the_probe_socket_tells_whether_the_kernel_reports_cgroups() {
        let mut buf = message(
            AF_INET,
            &[127, 0, 0, 1],
            40_000,
            0,
            51,
            &[(INET_DIAG_CGROUP_ID, 1u64.to_ne_bytes().to_vec())],
        );
        buf.extend(message(AF_INET, &[127, 0, 0, 1], 40_001, 0, 52, &[]));
        let sockets = parse(&buf).sockets;
        assert_eq!(cgroup_reported(&sockets, 51), Some(true));
        assert_eq!(cgroup_reported(&sockets, 52), Some(false));
        assert_eq!(cgroup_reported(&sockets, 53), None, "not in the dump");
    }

    // A destroy event is a dump message: the kernel sends it once the socket
    // is gone, when its inode may already read 0, so the port is what names
    // it.
    #[test]
    fn a_destroy_event_names_the_port_whatever_its_inode() {
        let part = parse(&message(AF_INET6, &[0u8; 16], 47_001, 1000, 0, &[]));
        assert_eq!(part.sockets.len(), 1);
        assert_eq!(part.sockets[0].local.port(), 47_001);
    }

    #[test]
    fn nothing_identifying_is_rendered() {
        let binding = parse(&message(AF_INET, &[10, 66, 3, 7], 47_034, 1000, 4243, &[])).sockets[0];
        let rendered = format!("{binding:?}{:?}", FileId { dev: 77, ino: 4242 });
        assert!(!rendered.contains("47034") && !rendered.contains("10.66"));
        assert!(!rendered.contains("4242") && !rendered.contains("77"));
    }
}
