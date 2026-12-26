//! What people start. On Windows the agents and Git are console programs, and each would
//! open a console window of its own under a program that has none. So this one, which has
//! no console, starts the app with a hidden console that they all share.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{Command, ExitCode};

/// `CREATE_NO_WINDOW`: the program gets a console that is never shown.
#[cfg(windows)]
const HIDDEN_CONSOLE: u32 = 0x0800_0000;

fn main() -> ExitCode {
    let Ok(this) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let name = format!("orchestra-desktop{}", std::env::consts::EXE_SUFFIX);
    let mut app = Command::new(this.with_file_name(name));
    app.args(std::env::args_os().skip(1));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        app.creation_flags(HIDDEN_CONSOLE);
    }
    match app.spawn() {
        Ok(_) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
