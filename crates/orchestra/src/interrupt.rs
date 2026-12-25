//! Ctrl+C (Go: `signal.NotifyContext(ctx, os.Interrupt)`). Windows uses the console
//! handler in `orchestra-platform`; Linux and macOS wait for SIGINT with tokio's `signal`,
//! which needs no unsafe code here.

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
