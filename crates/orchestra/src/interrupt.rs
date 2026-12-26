//! Ctrl+C (Go: `signal.NotifyContext(ctx, os.Interrupt)`). Windows uses the console
//! handler in `orchestra-platform`; Linux and macOS wait for SIGINT with tokio's `signal`,
//! which needs no unsafe code here.
//!
//! Agents run in process groups of their own on Linux and macOS, so a closed terminal, `kill` and
//! Ctrl+\ don't reach them either: [`on_end`] catches those too (Go: `internal/interrupt`). On
//! Windows their Job Object ends them with the program.

use std::io;

/// Calls `f` on each Ctrl+C (and Ctrl+Break on Windows) from now on, instead of ending
/// the program. Install it once per process. `f` must be quick and must not panic.
///
/// # Errors
///
/// The handler couldn't be installed; Ctrl+C then ends the program as before.
#[cfg(windows)]
pub(crate) fn on_interrupt(f: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    orchestra_platform::interrupt::on_interrupt(f)
}

/// Calls `f` on each Ctrl+C (SIGINT) from now on, instead of ending the program. `f` runs
/// on a thread of its own, not in the signal handler.
///
/// # Errors
///
/// The handler couldn't be installed; Ctrl+C then ends the program as before.
#[cfg(unix)]
pub(crate) fn on_interrupt(f: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    use tokio::signal::unix::SignalKind;
    on_signals(&[SignalKind::interrupt().as_raw_value()], move |_| f())
}

/// What `chat | head` counts as: nobody reads the output any more (SIGPIPE, which Rust programs
/// ignore, so that the write fails instead).
pub(crate) const CLOSED_OUTPUT: i32 = 13;

/// What a shell shows for a program that `signal` ended.
pub(crate) fn exit_code(signal: i32) -> i32 {
    128 + signal
}

/// Calls `f` with `None` on each Ctrl+C, and on Linux and macOS with the signal's number on
/// SIGTERM, SIGHUP and SIGQUIT, from now on, instead of ending the program.
///
/// # Errors
///
/// A handler couldn't be installed.
pub(crate) fn on_end(f: impl Fn(Option<i32>) + Send + Sync + 'static) -> io::Result<()> {
    #[cfg(windows)]
    return on_interrupt(move || f(None));
    #[cfg(unix)]
    {
        use tokio::signal::unix::SignalKind;
        let ctrl_c = SignalKind::interrupt().as_raw_value();
        let hangup = SignalKind::hangup().as_raw_value();
        let mut signals = vec![
            ctrl_c,
            SignalKind::terminate().as_raw_value(),
            SignalKind::quit().as_raw_value(),
        ];
        // nohup starts a program with SIGHUP ignored, and it must stay so. The others are caught
        // even then, as in Go: a script starts its background jobs with SIGQUIT ignored.
        if !orchestra_platform::signals::is_ignored(hangup) {
            signals.push(hangup);
        }
        on_signals(&signals, move |raw| f((raw != ctrl_c).then_some(raw)))
    }
}

/// Calls `f` with each of these signals from now on, instead of what they normally do. `f`
/// runs on a thread of its own, not in the signal handler.
///
/// # Errors
///
/// A handler couldn't be installed. Signals before it in the list are then caught and lost.
#[cfg(unix)]
pub(crate) fn on_signals(
    signals: &[i32],
    f: impl Fn(i32) + Send + Sync + 'static,
) -> io::Result<()> {
    use std::sync::Arc;
    use tokio::signal::unix::{SignalKind, signal};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()?;
    let (installed, result) = std::sync::mpsc::channel();
    let (signals, f) = (signals.to_vec(), Arc::new(f));
    // The thread comes first: a handler without a thread to answer it would make Ctrl+C
    // do nothing at all.
    std::thread::Builder::new()
        .name("orchestra-interrupt".to_owned())
        .spawn(move || {
            runtime.block_on(async {
                for raw in signals {
                    let mut caught = match signal(SignalKind::from_raw(raw)) {
                        Ok(caught) => caught,
                        Err(err) => {
                            let _ = installed.send(Err(err));
                            return;
                        }
                    };
                    let f = Arc::clone(&f);
                    tokio::spawn(async move {
                        while caught.recv().await.is_some() {
                            f(raw);
                        }
                    });
                }
                let _ = installed.send(Ok(()));
                std::future::pending::<()>().await;
            });
        })?;
    result
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("the interrupt thread ended")))
}
