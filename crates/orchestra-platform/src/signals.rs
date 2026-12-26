//! Whether this program was started with a signal ignored, as `nohup` does with SIGHUP (Go:
//! `signal.Ignored`). Only for Linux and macOS.

#[cfg(target_vendor = "apple")]
mod apple;

/// Whether this program ignores `signal`. Ask before a handler is installed. Where the system
/// can't be asked, the answer is no.
#[must_use]
pub fn is_ignored(signal: i32) -> bool {
    #[cfg(target_vendor = "apple")]
    return apple::is_ignored(signal);
    #[cfg(not(target_vendor = "apple"))]
    return std::fs::read_to_string("/proc/self/status")
        .is_ok_and(|status| ignores(&status, signal));
}

/// Reads the mask in the `SigIgn:` line of Linux's `/proc/self/status`.
#[cfg_attr(
    target_vendor = "apple",
    allow(dead_code, reason = "tested on every system")
)]
fn ignores(status: &str, signal: i32) -> bool {
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask >> (signal - 1) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_signals_are_read_from_the_mask() {
        let status = "Name:\tx\nSigBlk:\t0000000000000000\nSigIgn:\t0000000000001001\n";
        assert!(ignores(status, 1) && ignores(status, 13));
        assert!(!ignores(status, 2) && !ignores(status, 15));
        assert!(!ignores("", 1) && !ignores("SigIgn:\tx", 1));
    }

    /// Rust programs start with SIGPIPE (13) ignored, and nothing here ignores SIGTERM (15).
    #[test]
    fn this_program_ignores_only_sigpipe() {
        assert!(is_ignored(13));
        assert!(!is_ignored(15));
    }
}
