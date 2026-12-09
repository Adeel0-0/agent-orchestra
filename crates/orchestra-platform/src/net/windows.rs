//! The Windows listening socket behind [`super::reserve_loopback_listener`].
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-09, PR 3A: feature `Win32_Networking_WinSock`). Each `unsafe` block does one
//! call and says why it is sound.
#![allow(unsafe_code)]

use std::io;
use std::net::TcpListener;
use std::os::windows::io::{FromRawSocket, OwnedSocket, RawSocket};

use windows_sys::Win32::Networking::WinSock::{
    AF_INET, IN_ADDR, IN_ADDR_0, INADDR_LOOPBACK, INVALID_SOCKET, IPPROTO_TCP, SO_EXCLUSIVEADDRUSE,
    SOCK_STREAM, SOCKADDR, SOCKADDR_IN, SOCKET, SOCKET_ERROR, SOL_SOCKET,
    WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADATA, WSASocketW, WSAStartup, bind, listen,
    setsockopt,
};

/// Go's `syscall.SOMAXCONN` on Windows (the system's largest backlog). windows-sys
/// still has the old value 5.
const BACKLOG: i32 = 0x7fff_ffff;

/// The socket option a listener gets before `bind`.
#[derive(Clone, Copy)]
pub(super) enum Share {
    /// `SO_EXCLUSIVEADDRUSE`: what the app uses.
    Exclusive,
    /// `SO_REUSEADDR`: only for the test that tries to steal the port.
    #[cfg(test)]
    Reuse,
}

/// A listener on 127.0.0.1:`port` with `SO_EXCLUSIVEADDRUSE` set before `bind`.
pub(super) fn exclusive_loopback_listener(port: u16) -> io::Result<TcpListener> {
    loopback_listener(port, Share::Exclusive)
}

pub(super) fn loopback_listener(port: u16, share: Share) -> io::Result<TcpListener> {
    start_winsock()?;
    // SAFETY: plain values and a null protocol-info pointer, which WSASocketW allows.
    // The flags match the standard library's sockets: overlapped, so tokio can poll
    // it, and not inherited by child processes.
    let raw: SOCKET = unsafe {
        WSASocketW(
            i32::from(AF_INET),
            SOCK_STREAM,
            IPPROTO_TCP,
            std::ptr::null(),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if raw == INVALID_SOCKET {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a new, valid socket that nothing else owns; the OwnedSocket
    // closes it on every path from here on.
    let socket = unsafe { OwnedSocket::from_raw_socket(raw as RawSocket) };
    let option = match share {
        Share::Exclusive => SO_EXCLUSIVEADDRUSE,
        #[cfg(test)]
        Share::Reuse => windows_sys::Win32::Networking::WinSock::SO_REUSEADDR,
    };
    let on: i32 = 1;
    // SAFETY: `raw` is open (owned by `socket`); the value pointer and length describe
    // the local `on`, which outlives the call.
    let set = unsafe {
        setsockopt(
            raw,
            SOL_SOCKET,
            option,
            (&raw const on).cast(),
            size_of::<i32>() as i32,
        )
    };
    if set == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    let addr = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: port.to_be(),
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: INADDR_LOOPBACK.to_be(),
            },
        },
        sin_zero: [0; 8],
    };
    // SAFETY: `raw` is open; the address pointer and length describe the local `addr`,
    // a SOCKADDR_IN, which outlives the call.
    let bound = unsafe {
        bind(
            raw,
            (&raw const addr).cast::<SOCKADDR>(),
            size_of::<SOCKADDR_IN>() as i32,
        )
    };
    if bound == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is open and bound.
    if unsafe { listen(raw, BACKLOG) } == SOCKET_ERROR {
        return Err(io::Error::last_os_error());
    }
    Ok(TcpListener::from(socket))
}

/// Starts Winsock for this process. Calls are counted and Winsock is never stopped,
/// as with the standard library.
fn start_winsock() -> io::Result<()> {
    let mut data = WSADATA::default();
    // SAFETY: `data` is a valid, writable WSADATA for the call.
    let code = unsafe { WSAStartup(0x0202, &raw mut data) };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: TestLauncherSocketIsRandomPortAndIPv4Loopback, plus the exclusive address
    /// Go's `exclusiveAddrUse` sets: another socket with `SO_REUSEADDR` can't take the
    /// port.
    #[test]
    fn the_port_cannot_be_taken_even_with_reuseaddr() {
        let listener = exclusive_loopback_listener(0).unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip().to_string(), "127.0.0.1");
        assert_ne!(addr.port(), 0);
        assert!(loopback_listener(addr.port(), Share::Reuse).is_err());
        assert!(exclusive_loopback_listener(addr.port()).is_err());
        assert!(std::net::TcpStream::connect(addr).is_ok());
    }

    /// Without the option, the same steal works: the test above checks something real.
    #[test]
    fn reuseaddr_can_share_a_port_without_the_option() {
        let first = loopback_listener(0, Share::Reuse).unwrap();
        let port = first.local_addr().unwrap().port();
        assert!(loopback_listener(port, Share::Reuse).is_ok());
    }
}
