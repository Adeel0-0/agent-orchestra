//! Each test names the Go test in `cmd/orchestra` (`packaging_test.go`) it matches. The
//! command itself is run in `tests/cli.rs` and compared with Go in `tests/parity`.

use super::*;

/// Go: `TestLauncherFilesQuoteTheExecutablePath`.
#[test]
fn launcher_files_quote_the_executable_path() {
    // Desktop Entry spec: quote the argument (\" \$), then escape backslashes again.
    assert_eq!(
        desktop_entry(r#"/home/ada/my "tools"/orchestra $HOME"#),
        "[Desktop Entry]\nType=Application\nName=Agent Orchestra\nComment=Coding agents workspace\n\
         Exec=\"/home/ada/my \\\\\"tools\\\\\"/orchestra \\\\$HOME\" ui\nTerminal=true\n\
         Categories=Development;\n"
    );
    assert!(desktop_entry(r"/a\b`c").contains("Exec=\"/a\\\\\\\\b\\\\`c\" ui\n"));
    assert_eq!(
        command_script("/Users/ada/it's here/orchestra"),
        "#!/bin/sh\n# Agent Orchestra launcher (orchestra shortcut)\n\
         exec '/Users/ada/it'\\''s here/orchestra' ui\n"
    );
}

/// Go: `shortcutPath`.
#[test]
fn the_launcher_goes_where_the_system_looks() {
    let with = |vars: &'static [(&str, &str)]| {
        shortcut_path(|name| {
            let found = vars.iter().find(|(n, _)| *n == name);
            found.map(|(_, value)| OsString::from(value))
        })
    };
    if cfg!(windows) {
        assert_eq!(
            with(&[("APPDATA", r"C:\Users\a\AppData\Roaming")]).unwrap(),
            r"C:\Users\a\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Agent Orchestra.lnk"
        );
        assert_eq!(
            with(&[("APPDATA", "")]).unwrap_err(),
            "APPDATA is not set, so the Start menu folder is unknown"
        );
        return;
    }
    assert_eq!(with(&[]).unwrap_err(), "$HOME is not defined");
    if cfg!(target_os = "macos") {
        assert_eq!(
            with(&[("HOME", "/Users/a")]).unwrap(),
            "/Users/a/Applications/Agent Orchestra.command"
        );
        return;
    }
    let home = "/home/a/.local/share/applications/agent-orchestra.desktop";
    assert_eq!(with(&[("HOME", "/home//a/")]).unwrap(), home);
    assert_eq!(
        with(&[("HOME", "/home/a"), ("XDG_DATA_HOME", "")]).unwrap(),
        home
    );
    assert_eq!(
        with(&[("HOME", "/home/a"), ("XDG_DATA_HOME", "/data")]).unwrap(),
        "/data/applications/agent-orchestra.desktop"
    );
}

/// No Go test: Go keeps the raw bytes (`PORTING.md`). A launcher for a changed path would
/// start another program, or none.
#[cfg(unix)]
#[test]
fn a_folder_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStringExt as _;
    let home = |name: &str| (name == "HOME").then(|| OsString::from_vec(b"/home/\xff".to_vec()));
    assert_eq!(
        shortcut_path(home).unwrap_err(),
        "$HOME is not valid Unicode"
    );
}
