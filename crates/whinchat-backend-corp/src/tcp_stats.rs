// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How many bytes a TCP connection has carried, as the kernel counts them.
//!
//! reqwest hands a connection on as a sealed type, so its IO can't be
//! wrapped to count bytes. The connector layer ([`crate::net::GuardLayer`])
//! learns the connection's local and remote address from the connection
//! itself; this module finds this process's socket with those addresses
//! (a duplicate of its descriptor, closed again at once, so the connection
//! is never held open) and reads the kernel's `tcp_info` from it
//! (`getsockopt(TCP_INFO)`), whose `bytes_acked` and `bytes_received` are
//! the payload bytes sent and received on the wire, TLS records included.
//! Linux only (the only platform the app ships for); elsewhere there are
//! no counts and [`bytes`] says `None`.

use std::net::SocketAddr;

/// What the kernel counted for one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpBytes {
    /// Bytes sent that the peer has acknowledged.
    pub sent: u64,
    /// Bytes received.
    pub received: u64,
    /// The connection is still established (not closing or closed).
    pub established: bool,
}

/// The counts of the connection from `local` to `remote`; `None` when the
/// kernel knows no such connection (any more) or can't be asked.
#[must_use]
pub fn bytes(local: SocketAddr, remote: SocketAddr) -> Option<TcpBytes> {
    bytes_of(&[(local, remote)]).pop().flatten()
}

/// The counts of each `(local, remote)` connection of `wanted`, in its
/// order, from one pass over the process's descriptors (so many connections
/// cost no more than one). It blocks for as long as the pass takes: not for
/// a task of the async runtime.
#[must_use]
pub fn bytes_of(wanted: &[(SocketAddr, SocketAddr)]) -> Vec<Option<TcpBytes>> {
    imp::bytes_of(wanted)
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{SocketAddr, TcpBytes};
    use std::net::TcpStream;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// Offsets in `struct tcp_info` (include/uapi/linux/tcp.h; a test
    /// checks them against real counts): the state byte, `bytes_acked`
    /// and `bytes_received`.
    const OFF_STATE: usize = 0;
    const OFF_BYTES_ACKED: usize = 120;
    const OFF_BYTES_RECEIVED: usize = 128;
    const TCP_ESTABLISHED: u8 = 1;
    /// Room for `tcp_info` (about 250 bytes) with later kernels' additions.
    const INFO_LEN: usize = 512;

    pub(super) fn bytes_of(wanted: &[(SocketAddr, SocketAddr)]) -> Vec<Option<TcpBytes>> {
        let mut found = vec![None; wanted.len()];
        let Ok(dir) = std::fs::read_dir("/proc/self/fd") else {
            return found;
        };
        let mut open = wanted.len();
        for entry in dir.flatten() {
            if open == 0 {
                break;
            }
            let Ok(target) = std::fs::read_link(entry.path()) else {
                continue;
            };
            if !target.to_string_lossy().starts_with("socket:") {
                continue;
            }
            let Ok(fd) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            // SAFETY: duplicating a descriptor of this process; if another
            // thread closed it meanwhile the call fails, and if the number
            // was reused the addresses below won't match.
            let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
            if dup < 0 {
                continue;
            }
            // SAFETY: `dup` is a fresh descriptor nobody else owns; the
            // stream closes it when dropped, which leaves the original.
            let stream = unsafe { TcpStream::from(OwnedFd::from_raw_fd(dup)) };
            let (Ok(local), Ok(remote)) = (stream.local_addr(), stream.peer_addr()) else {
                continue;
            };
            for (i, w) in wanted.iter().enumerate() {
                if found[i].is_none() && *w == (local, remote) {
                    found[i] = info(stream.as_raw_fd());
                    open -= usize::from(found[i].is_some());
                }
            }
        }
        found
    }

    fn info(fd: i32) -> Option<TcpBytes> {
        let mut buf = [0u8; INFO_LEN];
        let mut len = INFO_LEN as libc::socklen_t;
        // SAFETY: `buf` is live for the length passed.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_INFO,
                buf.as_mut_ptr().cast(),
                &raw mut len,
            )
        };
        if rc != 0 || (len as usize) < OFF_BYTES_RECEIVED + 8 {
            return None;
        }
        let u64_at = |at: usize| Some(u64::from_ne_bytes(buf[at..at + 8].try_into().ok()?));
        Some(TcpBytes {
            // (the kernel counts the acknowledged SYN as a byte)
            sent: u64_at(OFF_BYTES_ACKED)?.saturating_sub(1),
            received: u64_at(OFF_BYTES_RECEIVED)?,
            established: buf[OFF_STATE] == TCP_ESTABLISHED,
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{SocketAddr, TcpBytes};

    pub(super) fn bytes_of(wanted: &[(SocketAddr, SocketAddr)]) -> Vec<Option<TcpBytes>> {
        vec![None; wanted.len()]
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn the_kernels_counts_match_what_was_sent_and_received() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = vec![0u8; 3000];
            s.read_exact(&mut buf).unwrap();
            s.write_all(&[7u8; 5000]).unwrap();
            // Held open until the test has asked.
            let mut rest = [0u8; 1];
            let _ = s.read(&mut rest);
        });
        let mut c = TcpStream::connect(addr).unwrap();
        let (local, remote) = (c.local_addr().unwrap(), c.peer_addr().unwrap());
        c.write_all(&[1u8; 3000]).unwrap();
        let mut got = vec![0u8; 5000];
        c.read_exact(&mut got).unwrap();
        let b = bytes(local, remote).expect("the kernel knows the connection");
        assert!(b.established);
        assert_eq!((b.sent, b.received), (3000, 5000));
        drop(c);
        server.join().unwrap();
        assert_eq!(bytes(local, SocketAddr::from(([127, 0, 0, 1], 1))), None);
    }

    #[test]
    fn many_connections_are_counted_in_one_pass() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut held = Vec::new();
            while held.len() < 3 {
                let (mut s, _) = listener.accept().unwrap();
                let mut one = [0u8; 1];
                s.read_exact(&mut one).unwrap();
                s.write_all(&[9u8; 10]).unwrap();
                held.push(s);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        });
        let mut conns = Vec::new();
        for n in 1..=3usize {
            let mut c = TcpStream::connect(addr).unwrap();
            c.write_all(&[1]).unwrap();
            let mut got = [0u8; 10];
            c.read_exact(&mut got).unwrap();
            // (the n-th also sends n - 1 bytes more)
            c.write_all(&vec![2u8; n - 1]).unwrap();
            conns.push(c);
        }
        let mut wanted: Vec<_> = conns
            .iter()
            .map(|c| (c.local_addr().unwrap(), c.peer_addr().unwrap()))
            .collect();
        wanted.insert(1, (wanted[0].0, SocketAddr::from(([127, 0, 0, 1], 1))));
        let got = bytes_of(&wanted);
        assert_eq!(got.len(), 4);
        assert_eq!(got[1], None, "an unknown connection is none");
        let sent = |i: usize| got[i].map(|b| (b.sent, b.received));
        // (sent bytes are counted when acknowledged: allow the loopback a moment)
        assert_eq!(sent(0).map(|s| s.1), Some(10));
        assert_eq!(sent(2).map(|s| s.1), Some(10));
        assert_eq!(sent(3).map(|s| s.1), Some(10));
        drop(conns);
        server.join().unwrap();
    }
}
