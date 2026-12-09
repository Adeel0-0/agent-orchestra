//! `orchestra-rs`: the Rust port of the `orchestra` command line (Go: `cmd/orchestra`).
//! The Go program still ships; see `orchestra::cli` for what this one can do.

#![forbid(unsafe_code)]

use std::io::{self, Write as _};

use orchestra::cli::{self, Io};
use orchestra::core::bus::StopSignal;

fn main() {
    // First, before any thread or child: programs started later must not get copies of
    // this program's stdin, stdout and stderr, as with Go (Windows; see PORTING.md).
    if let Err(err) = orchestra_platform::process::stop_inheriting_std_handles() {
        let _ = writeln!(
            io::stderr(),
            "orchestra-rs: warning: programs it starts may hold its output open: {err}"
        );
    }
    let code = match cli::text_args(std::env::args_os().skip(1)) {
        Ok(args) => {
            // Not locked for the whole run: other threads (a panic message, the
            // daemon's) may need to write too.
            let (mut out, mut err) = (io::stdout(), io::stderr());
            let code = cli::run(
                &args,
                &mut Io {
                    out: &mut out,
                    err: &mut err,
                    // Given by Ctrl+C in `listen` and `start` (Windows only for now; on
                    // Linux and macOS Ctrl+C ends the program, see PORTING.md).
                    stop: StopSignal::new(),
                    catch_interrupt: true,
                },
            );
            let _ = out.flush();
            let _ = err.flush();
            code
        }
        Err(err) => {
            let _ = writeln!(io::stderr(), "orchestra-rs: {err}");
            cli::USAGE_EXIT
        }
    };
    std::process::exit(code);
}
