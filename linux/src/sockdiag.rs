//! Who owns one TCP connection, asked of the kernel directly: a netlink
//! `SOCK_DIAG` request for that one connection, answered with its owner's
//! user id. Reading `/proc/net/tcp` instead makes the kernel write out every
//! TCP connection on the machine for each question (about 1 ms with a few
//! dozen connections, more with more); this is a single lookup.
//!
//! Only the question and the answer are here, as plain functions of bytes
//! ([`request`], [`reply`]), so their layout is tested without a socket.
//! When the kernel cannot be asked (no `inet_diag`, a sandbox that forbids
//! netlink) [`owner`] says so and the caller reads `/proc/net/tcp` as before.
//! A kernel without `tcp_diag` answers "no such socket" (ENOENT) to every
//! question, so the caller reads `/proc` after that answer too.

use std::ffi::c_int;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::os::fd::{FromRawFd, OwnedFd};

unsafe extern "C" {
    fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
}

// The same values on every architecture `sys.rs` allows (x86, arm, aarch64, riscv).
const AF_NETLINK: c_int = 16;
const SOCK_RAW: c_int = 3;
const SOCK_NONBLOCK: c_int = 0o4000;
const SOCK_CLOEXEC: c_int = 0o2000000;
const NETLINK_SOCK_DIAG: c_int = 4;

const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const IPPROTO_TCP: u8 = 6;
const NLM_F_REQUEST: u16 = 1;
const NLMSG_ERROR: u16 = 2;
const SOCK_DIAG_BY_FAMILY: u16 = 20;
const ENOENT: i32 = 2;

/// `struct nlmsghdr`, then `struct inet_diag_req_v2` (8 bytes) with its
/// `struct inet_diag_sockid` (48 bytes).
const REQUEST_LEN: usize = 16 + 8 + 48;
/// `struct nlmsghdr`, then `struct inet_diag_msg`: its `idiag_uid` is the 4
/// bytes at 64 (family, state, timer, retrans, 48 of sockid, expires, rqueue, wqueue).
const UID_AT: usize = 16 + 64;
const REPLY_MIN: usize = 16 + 72;

/// What the kernel said about one connection.
#[derive(Debug, PartialEq)]
pub enum Answer {
    /// The user id that owns the socket.
    Uid(u32),
    /// It is not in the kernel's table (yet, or any more).
    Unknown,
}

/// The question: who owns the socket whose own end is `local` and whose far
/// end is `remote`?
fn request(local: SocketAddr, remote: SocketAddr) -> Option<Vec<u8>> {
    let family = match (local.ip(), remote.ip()) {
        (IpAddr::V4(_), IpAddr::V4(_)) => AF_INET,
        (IpAddr::V6(_), IpAddr::V6(_)) => AF_INET6,
        _ => return None,
    };
    let mut m = Vec::with_capacity(REQUEST_LEN);
    m.extend_from_slice(&(REQUEST_LEN as u32).to_ne_bytes());
    m.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    m.extend_from_slice(&NLM_F_REQUEST.to_ne_bytes());
    m.extend_from_slice(&[0; 8]); // sequence number, port id
    m.extend_from_slice(&[family, IPPROTO_TCP, 0, 0]);
    m.extend_from_slice(&u32::MAX.to_ne_bytes()); // any state
    m.extend_from_slice(&local.port().to_be_bytes());
    m.extend_from_slice(&remote.port().to_be_bytes());
    for ip in [local.ip(), remote.ip()] {
        let mut a = [0u8; 16]; // an IPv4 address fills the first 4 bytes
        match ip {
            IpAddr::V4(v) => a[..4].copy_from_slice(&v.octets()),
            IpAddr::V6(v) => a = v.octets(),
        }
        m.extend_from_slice(&a);
    }
    m.extend_from_slice(&[0; 4]); // any interface
    m.extend_from_slice(&[0xff; 8]); // no cookie
    debug_assert_eq!(m.len(), REQUEST_LEN);
    Some(m)
}

/// The answer, or `Err` for anything that is not the owner or a plain
/// "no such socket" (then the caller asks `/proc` instead).
fn reply(b: &[u8]) -> Result<Answer, ()> {
    let word = |at: usize, n: usize| b.get(at..at + n);
    let kind = u16::from_ne_bytes(word(4, 2).ok_or(())?.try_into().map_err(|_| ())?);
    match kind {
        NLMSG_ERROR => {
            let e = i32::from_ne_bytes(word(16, 4).ok_or(())?.try_into().map_err(|_| ())?);
            if e == -ENOENT { Ok(Answer::Unknown) } else { Err(()) }
        }
        SOCK_DIAG_BY_FAMILY if b.len() >= REPLY_MIN => {
            Ok(Answer::Uid(u32::from_ne_bytes(word(UID_AT, 4).ok_or(())?.try_into().map_err(|_| ())?)))
        }
        _ => Err(()),
    }
}

/// Ask the kernel who owns the connection with this `local` and `remote`
/// end. `Err` when it could not be asked.
pub fn owner(local: SocketAddr, remote: SocketAddr) -> Result<Answer, ()> {
    let q = request(local, remote).ok_or(())?;
    // SAFETY: socket returns a new descriptor or -1; a new one is ours to own.
    let fd = unsafe { socket(AF_NETLINK, SOCK_RAW | SOCK_NONBLOCK | SOCK_CLOEXEC, NETLINK_SOCK_DIAG) };
    if fd < 0 {
        return Err(());
    }
    // SAFETY: `fd` is open and nothing else owns it.
    let mut s = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    s.write_all(&q).map_err(|_| ())?;
    // The kernel answers inside the write, so the reply is already waiting; a
    // socket that would block instead is not one to trust.
    let mut buf = [0u8; 512];
    let n = s.read(&mut buf).map_err(|_| ())?;
    reply(&buf[..n])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    #[test]
    fn the_question_has_the_kernels_layout() {
        let q = request("127.0.0.1:40000".parse().unwrap(), "127.0.0.1:8790".parse().unwrap()).unwrap();
        assert_eq!(q.len(), 72);
        assert_eq!(u32::from_ne_bytes(q[0..4].try_into().unwrap()), 72, "length");
        assert_eq!(u16::from_ne_bytes(q[4..6].try_into().unwrap()), 20, "SOCK_DIAG_BY_FAMILY");
        assert_eq!((q[16], q[17]), (2, 6), "IPv4, TCP");
        assert_eq!(&q[20..24], &[0xff; 4], "any state");
        assert_eq!(&q[24..26], &40000u16.to_be_bytes(), "own port");
        assert_eq!(&q[26..28], &8790u16.to_be_bytes(), "far port");
        assert_eq!(&q[28..32], &[127, 0, 0, 1], "own address");
        assert_eq!(&q[44..48], &[127, 0, 0, 1], "far address");
        assert_eq!(&q[64..72], &[0xff; 8], "no cookie");
        let six = request("[::1]:1".parse().unwrap(), "[::1]:2".parse().unwrap()).unwrap();
        assert_eq!(six[16], 10, "IPv6");
        assert!(request("127.0.0.1:1".parse().unwrap(), "[::1]:2".parse().unwrap()).is_none(), "mixed families");
    }

    #[test]
    fn the_answer_is_read_from_the_right_place() {
        let mut r = vec![0u8; 88];
        r[4..6].copy_from_slice(&20u16.to_ne_bytes());
        r[80..84].copy_from_slice(&1000u32.to_ne_bytes());
        assert_eq!(reply(&r), Ok(Answer::Uid(1000)));
        assert_eq!(reply(&r[..87]), Err(()), "cut short");
        let mut e = vec![0u8; 36];
        e[4..6].copy_from_slice(&2u16.to_ne_bytes());
        e[16..20].copy_from_slice(&(-2i32).to_ne_bytes());
        assert_eq!(reply(&e), Ok(Answer::Unknown), "no such socket");
        e[16..20].copy_from_slice(&(-1i32).to_ne_bytes());
        assert_eq!(reply(&e), Err(()), "refused: ask /proc");
        assert_eq!(reply(&[]), Err(()));
    }

    /// A real connection: the kernel names this process's user for both ends,
    /// and nothing for one that does not exist. Tests run where netlink is allowed (CI, a desktop).
    #[test]
    fn the_kernel_names_the_owner_of_a_real_connection() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (srv, _) = l.accept().unwrap();
        let a = owner(c.local_addr().unwrap(), c.peer_addr().unwrap()).expect("the kernel answers over netlink");
        assert_eq!(a, Answer::Uid(crate::sys::uid()), "the client's end");
        assert_eq!(owner(srv.local_addr().unwrap(), srv.peer_addr().unwrap()), Ok(Answer::Uid(crate::sys::uid())));
        drop((c, srv));
        let gone = "127.0.0.1:1".parse().unwrap();
        assert_eq!(owner(gone, "127.0.0.1:2".parse().unwrap()), Ok(Answer::Unknown));
    }
}
