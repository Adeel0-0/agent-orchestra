//! The app server's listening socket (Go: `ReserveListener` in
//! `internal/app/launcher.go`).

#[cfg(windows)]
mod windows;

use std::io;
use std::net::TcpListener;

/// A listener on a free port of 127.0.0.1, never all interfaces and never IPv6.
///
/// On Windows the socket gets `SO_EXCLUSIVEADDRUSE` before `bind`, as Go's
/// `exclusiveAddrUse` does, so no other program can bind the same port, not even with
/// `SO_REUSEADDR`. It isn't inherited by child processes. On Linux and macOS it is
/// the standard library's listener, which, like Go's, sets `SO_REUSEADDR`.
///
/// # Errors
///
/// The socket, option, bind or listen error.
pub fn reserve_loopback_listener() -> io::Result<TcpListener> {
    #[cfg(windows)]
    {
        windows::exclusive_loopback_listener(0)
    }
    #[cfg(not(windows))]
    {
        TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
    }
}
