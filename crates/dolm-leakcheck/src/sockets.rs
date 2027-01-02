//! The TCP and UDP sockets a process tree holds.
//!
//! On Linux this reads `/proc`: each process's open file descriptors name
//! socket inodes, and the process's view of `/proc/net/{tcp,udp}{,6}` maps
//! them to addresses. On Windows it asks the IP Helper API for its tables,
//! which carry the owning process. Unix domain sockets and named pipes are
//! local by construction and aren't listed.

use std::io;
use std::net::{IpAddr, SocketAddr};

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Socket {
    pub pid: u32,
    pub process: String,
    pub proto: Proto,
    pub local: SocketAddr,
    /// The peer of a connected TCP socket. None for listeners and UDP.
    pub remote: Option<SocketAddr>,
    pub listening: bool,
}

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
}

/// Every process running now.
pub fn processes() -> io::Result<Vec<Process>> {
    imp::processes()
}

/// `root` and all its children, grandchildren and so on.
pub fn descendants(root: u32) -> io::Result<Vec<Process>> {
    let all = processes()?;
    let mut tree: Vec<Process> = all.iter().filter(|p| p.pid == root).cloned().collect();
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i].pid;
        for p in &all {
            if p.parent == parent && p.pid != parent && !tree.iter().any(|t| t.pid == p.pid) {
                tree.push(p.clone());
            }
        }
        i += 1;
    }
    Ok(tree)
}

/// Processes whose executable is called `name`, with or without `.exe`.
pub fn find_processes(name: &str) -> io::Result<Vec<Process>> {
    let want = name.trim_end_matches(".exe");
    Ok(processes()?
        .into_iter()
        .filter(|p| p.name.trim_end_matches(".exe") == want)
        .collect())
}

/// The TCP and UDP sockets the given processes hold.
pub fn sockets(processes: &[Process]) -> io::Result<Vec<Socket>> {
    imp::sockets(processes)
}

/// The sockets that shouldn't be there. Without `allow_automation` that's
/// all of them. With it, one kind is let through: a listener on the
/// loopback address, and loopback connections to or from its port. That's
/// how WebDriver reaches a webview (WebKit's automation server, WebView2's
/// debugging port), and it exists only because a test drives the window.
/// Everything else, any other port and any non-loopback address, stays
/// unexpected.
pub fn unexpected(sockets: &[Socket], allow_automation: bool) -> Vec<Socket> {
    if !allow_automation {
        return sockets.to_vec();
    }
    let ports: Vec<u16> = sockets
        .iter()
        .filter(|s| s.proto == Proto::Tcp && s.listening && s.local.ip().is_loopback())
        .map(|s| s.local.port())
        .collect();
    sockets
        .iter()
        .filter(|s| {
            let allowed = s.proto == Proto::Tcp
                && s.local.ip().is_loopback()
                && (s.listening && ports.contains(&s.local.port())
                    || s.remote.is_some_and(|r| {
                        r.ip().is_loopback()
                            && (ports.contains(&r.port()) || ports.contains(&s.local.port()))
                    }));
            !allowed
        })
        .cloned()
        .collect()
}

fn addr(ip: impl Into<IpAddr>, port: u16) -> SocketAddr {
    SocketAddr::new(ip.into(), port)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::io;
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

    use super::{Process, Proto, Socket, addr};

    pub fn processes() -> io::Result<Vec<Process>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir("/proc")?.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            // "pid (comm) state ppid ...", and comm may contain spaces or ')'.
            let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
                continue;
            };
            let name = stat[open + 1..close].to_owned();
            let parent = stat[close + 1..]
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            // comm is cut at 15 bytes; the executable's name isn't.
            let name = std::fs::read_link(format!("/proc/{pid}/exe"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or(name);
            out.push(Process { pid, parent, name });
        }
        Ok(out)
    }

    pub fn sockets(processes: &[Process]) -> io::Result<Vec<Socket>> {
        let mut out = Vec::new();
        for p in processes {
            let inodes = socket_inodes(p.pid);
            if inodes.is_empty() {
                continue;
            }
            let table = net_table(p.pid);
            for inode in inodes {
                if let Some((proto, local, remote, listening)) = table.get(&inode) {
                    out.push(Socket {
                        pid: p.pid,
                        process: p.name.clone(),
                        proto: *proto,
                        local: *local,
                        remote: *remote,
                        listening: *listening,
                    });
                }
            }
        }
        Ok(out)
    }

    fn socket_inodes(pid: u32) -> Vec<u64> {
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            return Vec::new();
        };
        fds.flatten()
            .filter_map(|fd| std::fs::read_link(fd.path()).ok())
            .filter_map(|target| {
                let t = target.to_str()?;
                t.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
            })
            .collect()
    }

    type Entry = (Proto, SocketAddr, Option<SocketAddr>, bool);

    fn net_table(pid: u32) -> HashMap<u64, Entry> {
        let mut map = HashMap::new();
        for (file, proto, v6) in [
            ("tcp", Proto::Tcp, false),
            ("tcp6", Proto::Tcp, true),
            ("udp", Proto::Udp, false),
            ("udp6", Proto::Udp, true),
        ] {
            let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/net/{file}")) else {
                continue;
            };
            for line in text.lines().skip(1) {
                if let Some((inode, entry)) = parse_line(line, proto, v6) {
                    map.insert(inode, entry);
                }
            }
        }
        map
    }

    /// One line of `/proc/net/tcp` and friends: addresses are hex, with the
    /// address in the kernel's byte order, and state 0A is LISTEN.
    pub(super) fn parse_line(line: &str, proto: Proto, v6: bool) -> Option<(u64, Entry)> {
        let f: Vec<&str> = line.split_whitespace().collect();
        let local = parse_addr(f.get(1)?, v6)?;
        let remote = parse_addr(f.get(2)?, v6)?;
        let state = u8::from_str_radix(f.get(3)?, 16).ok()?;
        let inode = f.get(9)?.parse().ok()?;
        let listening = proto == Proto::Tcp && state == 0x0A;
        let connected = proto == Proto::Tcp && !listening && remote.port() != 0;
        Some((
            inode,
            (proto, local, connected.then_some(remote), listening),
        ))
    }

    fn parse_addr(s: &str, v6: bool) -> Option<SocketAddr> {
        let (ip, port) = s.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        if v6 {
            let mut bytes = [0u8; 16];
            for (i, word) in bytes.chunks_mut(4).enumerate() {
                let w = u32::from_str_radix(ip.get(i * 8..i * 8 + 8)?, 16).ok()?;
                word.copy_from_slice(&w.to_ne_bytes());
            }
            Some(addr(Ipv6Addr::from(bytes), port))
        } else {
            let w = u32::from_str_radix(ip, 16).ok()?;
            Some(addr(Ipv4Addr::from(w.to_ne_bytes()), port))
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::net::{Ipv4Addr, Ipv6Addr};

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_LISTEN, MIB_TCP6ROW_OWNER_PID,
        MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
        UDP_TABLE_OWNER_PID,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    use super::{Process, Proto, Socket, addr};

    pub fn processes() -> io::Result<Vec<Process>> {
        // SAFETY: plain Win32 calls; the snapshot handle is closed below and
        // the entry struct is sized as the API asks.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let mut out = Vec::new();
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut entry);
            while ok != 0 {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                out.push(Process {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    name: String::from_utf16_lossy(&entry.szExeFile[..len]),
                });
                ok = Process32NextW(snap, &mut entry);
            }
            CloseHandle(snap);
            Ok(out)
        }
    }

    /// Call one of the GetExtended*Table functions until the buffer fits.
    fn table(get: impl Fn(*mut core::ffi::c_void, *mut u32) -> u32) -> io::Result<Vec<u8>> {
        let mut size = 0u32;
        let mut buf: Vec<u8> = Vec::new();
        for _ in 0..8 {
            let status = get(buf.as_mut_ptr().cast(), &mut size);
            match status {
                0 => return Ok(buf),
                // ERROR_INSUFFICIENT_BUFFER
                122 => buf = vec![0u8; size as usize + 4096],
                e => return Err(io::Error::from_raw_os_error(e as i32)),
            }
        }
        Err(io::Error::other("the socket table kept growing"))
    }

    /// The rows after the table's leading u32 count.
    fn rows<T: Copy>(buf: &[u8]) -> Vec<T> {
        if buf.len() < 4 {
            return Vec::new();
        }
        let n = u32::from_ne_bytes(buf[..4].try_into().unwrap()) as usize;
        let start = 4usize.next_multiple_of(align_of::<T>());
        (0..n)
            .filter_map(|i| {
                let at = start + i * size_of::<T>();
                let bytes = buf.get(at..at + size_of::<T>())?;
                // SAFETY: T is a plain repr(C) row struct, and `bytes` has
                // exactly its size.
                Some(unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<T>()) })
            })
            .collect()
    }

    fn port(p: u32) -> u16 {
        u16::from_be(p as u16)
    }

    pub fn sockets(processes: &[Process]) -> io::Result<Vec<Socket>> {
        let name = |pid: u32| {
            processes
                .iter()
                .find(|p| p.pid == pid)
                .map(|p| p.name.clone())
        };
        let mut out = Vec::new();
        // SAFETY for the four calls: the buffer and size come from `table`,
        // which grows the buffer to what the API reports.
        let tcp4 = table(|b, s| unsafe {
            GetExtendedTcpTable(b, s, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0)
        })?;
        for r in rows::<MIB_TCPROW_OWNER_PID>(&tcp4) {
            if let Some(process) = name(r.dwOwningPid) {
                let listening = r.dwState == MIB_TCP_STATE_LISTEN as u32;
                out.push(Socket {
                    pid: r.dwOwningPid,
                    process,
                    proto: Proto::Tcp,
                    local: addr(
                        Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()),
                        port(r.dwLocalPort),
                    ),
                    remote: (!listening).then(|| {
                        addr(
                            Ipv4Addr::from(r.dwRemoteAddr.to_ne_bytes()),
                            port(r.dwRemotePort),
                        )
                    }),
                    listening,
                });
            }
        }
        let tcp6 = table(|b, s| unsafe {
            GetExtendedTcpTable(b, s, 0, AF_INET6 as u32, TCP_TABLE_OWNER_PID_ALL, 0)
        })?;
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(&tcp6) {
            if let Some(process) = name(r.dwOwningPid) {
                let listening = r.dwState == MIB_TCP_STATE_LISTEN as u32;
                out.push(Socket {
                    pid: r.dwOwningPid,
                    process,
                    proto: Proto::Tcp,
                    local: addr(Ipv6Addr::from(r.ucLocalAddr), port(r.dwLocalPort)),
                    remote: (!listening)
                        .then(|| addr(Ipv6Addr::from(r.ucRemoteAddr), port(r.dwRemotePort))),
                    listening,
                });
            }
        }
        let udp4 = table(|b, s| unsafe {
            GetExtendedUdpTable(b, s, 0, AF_INET as u32, UDP_TABLE_OWNER_PID, 0)
        })?;
        for r in rows::<MIB_UDPROW_OWNER_PID>(&udp4) {
            if let Some(process) = name(r.dwOwningPid) {
                out.push(Socket {
                    pid: r.dwOwningPid,
                    process,
                    proto: Proto::Udp,
                    local: addr(
                        Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()),
                        port(r.dwLocalPort),
                    ),
                    remote: None,
                    listening: false,
                });
            }
        }
        let udp6 = table(|b, s| unsafe {
            GetExtendedUdpTable(b, s, 0, AF_INET6 as u32, UDP_TABLE_OWNER_PID, 0)
        })?;
        for r in rows::<MIB_UDP6ROW_OWNER_PID>(&udp6) {
            if let Some(process) = name(r.dwOwningPid) {
                out.push(Socket {
                    pid: r.dwOwningPid,
                    process,
                    proto: Proto::Udp,
                    local: addr(Ipv6Addr::from(r.ucLocalAddr), port(r.dwLocalPort)),
                    remote: None,
                    listening: false,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod imp {
    use std::io;

    use super::{Process, Socket};

    pub fn processes() -> io::Result<Vec<Process>> {
        Err(io::Error::other(
            "listing processes is implemented for Linux and Windows",
        ))
    }

    pub fn sockets(_: &[Process]) -> io::Result<Vec<Socket>> {
        Err(io::Error::other(
            "listing sockets is implemented for Linux and Windows",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tcp(local: &str, remote: Option<&str>, listening: bool) -> Socket {
        Socket {
            pid: 1,
            process: "dolm-app".into(),
            proto: Proto::Tcp,
            local: local.parse().unwrap(),
            remote: remote.map(|r| r.parse().unwrap()),
            listening,
        }
    }

    #[test]
    fn automation_allows_its_loopback_listener_and_nothing_else() {
        let listener = tcp("127.0.0.1:43931", None, true);
        let driver_in = tcp("127.0.0.1:43931", Some("127.0.0.1:36222"), false);
        let page_out = tcp("127.0.0.1:57462", Some("127.0.0.1:43931"), false);
        let other_local = tcp("127.0.0.1:50000", Some("127.0.0.1:8080"), false);
        let outside = tcp("10.0.0.5:50001", Some("93.184.215.14:443"), false);
        let all = vec![
            listener.clone(),
            driver_in,
            page_out,
            other_local.clone(),
            outside.clone(),
        ];

        assert_eq!(unexpected(&all, true), vec![other_local, outside]);
        assert_eq!(unexpected(&all, false).len(), 5);
        // A listener on all interfaces isn't loopback.
        assert_eq!(
            unexpected(&[tcp("0.0.0.0:43931", None, true)], true).len(),
            1
        );
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    #[allow(clippy::disallowed_types)] // the point is to open a socket and see it listed
    fn a_socket_this_process_opens_gets_listed() {
        let me = std::process::id();
        let before = sockets(&descendants(me).unwrap()).unwrap();
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let after = sockets(&descendants(me).unwrap()).unwrap();
        let find = |port: u16, proto: Proto| {
            after
                .iter()
                .any(|s| s.local.port() == port && s.proto == proto)
        };
        assert!(
            find(udp.local_addr().unwrap().port(), Proto::Udp),
            "{after:?}"
        );
        assert!(
            find(tcp.local_addr().unwrap().port(), Proto::Tcp),
            "{after:?}"
        );
        assert!(after.iter().any(|s| s.listening));
        assert_eq!(after.len(), before.len() + 2);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_net_lines_parse() {
        let line = "   0: 0100007F:AB9B 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 98765 1 0000000000000000 100 0 0 10 0";
        let (inode, (proto, local, remote, listening)) =
            imp::parse_line(line, Proto::Tcp, false).unwrap();
        assert_eq!(inode, 98765);
        assert_eq!(proto, Proto::Tcp);
        assert_eq!(local, "127.0.0.1:43931".parse().unwrap());
        assert_eq!(remote, None);
        assert!(listening);
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn this_process_is_its_own_tree() {
        let tree = descendants(std::process::id()).unwrap();
        assert_eq!(tree[0].pid, std::process::id());
    }
}
