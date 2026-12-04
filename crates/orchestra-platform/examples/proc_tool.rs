//! A test tool that finds, starts and stops programs with the Rust code. It is the Rust
//! match for `tests/parity/proctool` (Go), which documents the commands; this one has
//! no helper modes, because the comparison suite uses the Go tool as the tree to stop.
//! As an example, it is never built into a release.
//!
//! ```text
//! proc_tool resolve <name>                        prints "found <path>" or "none"
//! proc_tool start <program> [args...]             prints "ok" or "error: ..."
//! proc_tool tree kill|leftover <helper> <marker>  prints "stopped" or "error: ...", then
//!                                                 keeps the group until stdin closes
//! ```
//!
//! Wrong arguments exit with 2.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::Duration;

use orchestra_platform::find::{check_shim_arguments, resolve};
use orchestra_platform::process::{self, Group};
use orchestra_platform::proctree::{TIMEOUT, reap};

/// How long to wait for the main process to be reaped (Go: `pipeGrace + Timeout`).
const REAP_LIMIT: Duration = Duration::from_secs(15);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (result, ok) = match args.as_slice() {
        [command, name] if command == "resolve" => {
            match resolve(name) {
                Some(path) => println!("found {}", path.display()),
                None => println!("none"),
            }
            return ExitCode::SUCCESS;
        }
        [command, argv @ ..] if command == "start" && !argv.is_empty() => (start(argv), "ok"),
        [command, mode, helper, marker]
            if command == "tree" && (mode == "kill" || mode == "leftover") =>
        {
            let result = tree(mode == "leftover", helper, marker);
            report(result.as_ref().map(|_| ()).map_err(Clone::clone), "stopped");
            // Keep the group (on Windows, the job) until stdin closes, so the suite checks
            // the tree before closing the job could end what a broken stop left running.
            let _ = std::io::stdout().flush();
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            drop(result);
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("usage: proc_tool resolve|start|tree ...");
            return ExitCode::from(2);
        }
    };
    report(result, ok);
    ExitCode::SUCCESS
}

/// Prints `ok`, or the error on stdout so that the suite can compare its text.
fn report(result: Result<(), String>, ok: &str) {
    match result {
        Ok(()) => println!("{ok}"),
        Err(err) => println!("error: {err}"),
    }
}

/// Starts `argv` the way Go's `runner.StartStream` does, waits for it to exit, then
/// stops its group (Go: `Wait`, then `Kill`).
fn start(argv: &[String]) -> Result<(), String> {
    let (program, args) = argv.split_first().ok_or("empty command")?;
    let exe = resolve(program).ok_or_else(|| format!("command not found: {program}"))?;
    check_shim_arguments(&exe, args).map_err(|err| err.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (child, group) = spawn(cmd)?;
    stop(child, &group, true)
}

/// Starts `<helper> child <marker> stay|exit`, waits for its "ready" line, then stops
/// the group: while the child runs, or after it exits (`leftover`).
fn tree(leftover: bool, helper: &str, marker: &str) -> Result<Group, String> {
    let exe = resolve(helper).ok_or_else(|| format!("command not found: {helper}"))?;
    let then = if leftover { "exit" } else { "stay" };
    let mut cmd = Command::new(exe);
    cmd.args(["child", marker, then])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, group) = spawn(cmd)?;
    let ready = match child.stdout.take() {
        Some(out) => {
            let mut line = String::new();
            BufReader::new(out)
                .read_line(&mut line)
                .map(|_| line.trim_end() == "ready")
                .map_err(|err| err.to_string())
        }
        None => Ok(false),
    };
    let stopped = stop(child, &group, leftover);
    match ready {
        Ok(true) => stopped.map(|()| group),
        Ok(false) => Err(joined("the child did not print ready", stopped)),
        Err(err) => Err(joined(&err, stopped)),
    }
}

/// Starts `cmd` in its own process group (a Job Object on Windows), which it must be in.
fn spawn(mut cmd: Command) -> Result<(Child, Group), String> {
    process::spawn(&mut cmd, true).map_err(|err| err.to_string())
}

/// Stops everything in `group` and reaps `child` (Go: `Process.stop`). If the child is
/// expected to exit on its own, it is waited for first, so only what it left running
/// is stopped.
fn stop(mut child: Child, group: &Group, expect_exit: bool) -> Result<(), String> {
    if !expect_exit && !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = group.kill(); // confirm_stopped decides whether this worked
    }
    let reaped = reap(move || child.wait(), REAP_LIMIT);
    let stopped = group.confirm_stopped(TIMEOUT);
    match (stopped, reaped) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(err), Ok(())) | (Ok(()), Err(err)) => Err(err.to_string()),
        (Err(stop), Err(reap)) => Err(format!("{stop}; {reap}")),
    }
}

fn joined(first: &str, then: Result<(), String>) -> String {
    match then {
        Ok(()) => first.to_owned(),
        Err(err) => format!("{first}; {err}"),
    }
}
