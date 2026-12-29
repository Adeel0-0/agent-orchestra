//! A test tool that plays an agent's program while Orchestra asks it for its models
//! (`src/players/offer_tests.rs`). `cargo test` builds it next to the test binaries.
//!
//! The mode is the `ORCHESTRA_AGENT_HELPER` variable. In every mode it first adds a line with
//! its folder, some of its environment and its arguments to the file named by `STARTED`.
//!
//! - `replay`: the file named by `REPLIES` has one answer per line: a word, a tab, and what to
//!   print. Answers without a word are printed at once. Each line on stdin gets the first
//!   answer whose word is in it. If the file has a word, it then waits until stdin closes.
//! - `silent`: starts a `grandchild` and answers nothing for 60 s.
//! - `flood-out`, `flood-err`: write to stdout or stderr without end.
//! - `fail`: prints two lines on stderr, the first with an error in color, and exits with 1.
//! - `grandchild`: writes `MARKER` if it is still alive 3 s later.

use std::io::{self, BufRead as _, Write as _};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const MODE: &str = "ORCHESTRA_AGENT_HELPER";

fn main() -> ExitCode {
    let mode = std::env::var(MODE).unwrap_or_default();
    if mode == "grandchild" {
        std::thread::sleep(Duration::from_secs(3));
        let _ = std::env::var_os("MARKER").map(|marker| std::fs::write(marker, "alive"));
        return ExitCode::SUCCESS;
    }
    started();
    match mode.as_str() {
        "replay" => replay(),
        "silent" => {
            let child = std::env::current_exe().and_then(|exe| {
                Command::new(exe)
                    .env(MODE, "grandchild")
                    .stdin(Stdio::null())
                    .spawn()
            });
            if child.is_err() {
                return ExitCode::from(2);
            }
            std::thread::sleep(Duration::from_secs(60));
        }
        "flood-out" => flood(&mut io::stdout()),
        "flood-err" => flood(&mut io::stderr()),
        "fail" => {
            eprintln!("\u{1b}[31merror: unknown option '--safe-mode'\u{1b}[0m\n(Did you mean it?)");
            return ExitCode::from(1);
        }
        _ => {}
    }
    ExitCode::SUCCESS
}

fn started() {
    let Some(file) = std::env::var_os("STARTED") else {
        return;
    };
    let folder = std::env::current_dir().unwrap_or_default();
    let mut line = format!("cwd={}", folder.display());
    for name in ["HOME", "USERPROFILE", "GIT_CEILING_DIRECTORIES"] {
        let value = std::env::var(name).unwrap_or_default();
        line.push_str(&format!("|{name}={value}"));
    }
    for arg in std::env::args().skip(1) {
        line.push_str(&format!("|{arg}"));
    }
    let opened = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(file);
    let _ = opened.and_then(|mut file| writeln!(file, "{line}"));
}

fn replay() {
    let file = std::env::var_os("REPLIES").unwrap_or_default();
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut replies: Vec<(&str, &str)> = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    let talks = replies.iter().any(|(word, _)| !word.is_empty());
    replies.retain(|(word, reply)| {
        if word.is_empty() {
            println!("{reply}");
        }
        !word.is_empty()
    });
    if !talks {
        return;
    }
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        if let Some(at) = replies.iter().position(|(word, _)| line.contains(word)) {
            println!("{}", replies.remove(at).1);
        }
    }
}

fn flood(out: &mut dyn io::Write) {
    let line = [b'x'; 4096];
    while out
        .write_all(&line)
        .and_then(|()| out.write_all(b"\n"))
        .is_ok()
    {}
}
