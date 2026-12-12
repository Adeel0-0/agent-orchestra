//! Unit tests for the helpers behind the commands. Values were printed by Go 1.27.2
//! on Windows (amd64). The commands are tested by running the binary (`tests/cli.rs`).

use super::*;
use crate::core::bus::StopSignal;

/// Go: `time.Duration(f * float64(time.Second))`, measured, as `time.After` uses it.
#[test]
fn intervals_convert_like_go_and_never_panic() {
    assert_eq!(interval(2.0), Duration::from_secs(2));
    assert_eq!(interval(0.5), Duration::from_millis(500));
    assert_eq!(interval(0.25), Duration::from_millis(250));
    assert_eq!(
        interval(9.3e8),
        Duration::from_nanos(930_000_000_000_000_000)
    );
    assert_eq!(
        interval(9.223_372_036_8e9),
        Duration::from_nanos(9_223_372_036_799_998_976)
    );
    // Go: 0 or negative, so the wait ends at once.
    assert_eq!(interval(1e-10), Duration::ZERO);
    assert_eq!(interval(-1.0), Duration::ZERO);
    assert_eq!(interval(-1e300), Duration::ZERO);
    assert_eq!(interval(f64::NEG_INFINITY), Duration::ZERO);
    // Go on amd64: the smallest int64, so also at once. ARM64 saturates instead.
    let too_large = if cfg!(target_arch = "x86_64") {
        Duration::ZERO
    } else {
        Duration::from_nanos(i64::MAX.unsigned_abs())
    };
    for seconds in [9.3e9, 1e300, f64::INFINITY] {
        assert_eq!(interval(seconds), too_large, "{seconds}");
    }
    assert_eq!(interval(f64::NAN), Duration::ZERO);
}

#[test]
fn payloads_are_read_like_go_json_unmarshal() {
    let map = parse_payload(r#" { "b": 1.0, "a": [1, {"x": null}], "b": 2 } "#).unwrap();
    assert_eq!(
        pyjson::marshal(&pyjson::Value::from(&gojson::Value::Object(map))).unwrap(),
        r#"{"a": [1, {"x": null}], "b": 2}"#
    );
    for (text, msg) in [
        (
            "{bad}",
            "invalid character 'b' looking for beginning of object key string",
        ),
        (
            r#"{"a": 1} x"#,
            "invalid character 'x' after top-level value",
        ),
        ("{", "unexpected end of JSON input"),
        (" ", "unexpected end of JSON input"),
        (
            "1e999",
            "json: cannot unmarshal number 1e999 into Go value of type float64",
        ),
        (
            "[1, 1e999]",
            "json: cannot unmarshal number 1e999 into .1 of type float64",
        ),
        (
            r#"{"a/b~c": 1e999}"#,
            "json: cannot unmarshal number 1e999 into Go struct field .a~1b~0c of type float64",
        ),
        ("[1]", "payload must be a JSON object"),
        ("5", "payload must be a JSON object"),
        ("null", "payload must be a JSON object"),
    ] {
        assert_eq!(parse_payload(text).unwrap_err(), msg, "{text}");
    }
}

/// Go's `os.Exit` keeps the low 32 bits on Windows (`uint32(code)`); the low 8 bits that
/// Linux and macOS keep are among them.
#[test]
fn exit_codes_keep_the_low_32_bits() {
    assert_eq!(exit_code(0), 0);
    assert_eq!(exit_code(3), 3);
    assert_eq!(exit_code(-1), -1);
    assert_eq!(
        exit_code(0xC000_013A),
        i32::from_ne_bytes(0xC000_013A_u32.to_ne_bytes())
    );
    assert_eq!(exit_code(4_294_967_295), -1);
    assert_eq!(exit_code(0x1_0000_0102), 0x102);
}

/// A fresh folder under the system's temporary folder, removed at the end.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("orchestra-cli-unit-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn text(&self) -> String {
        self.0.to_str().unwrap().to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn start_in(cfg: &Config, stop: StopSignal) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = start_daemon(
        cfg,
        Duration::from_secs(60),
        &mut Io {
            out: &mut out,
            err: &mut err,
            stop,
            catch_interrupt: false,
        },
    );
    (
        code,
        String::from_utf8(out).unwrap(),
        String::from_utf8(err).unwrap(),
    )
}

/// Go: `cmdStart` after the configuration: `daemon.New`, the started line, then
/// `d.Start` until the context ends, then 0 with nothing more printed. A stop given
/// before the call still lets the first tick happen, and `Start` saves the cursor.
#[test]
fn start_runs_the_daemon_until_stopped() {
    let temp = TempDir::new("start");
    let cfg = Config {
        workspace_root: temp.text(),
        watch_paths: Some(vec![".".to_owned(), "src's".to_owned()]),
        ..Config::default()
    };
    let stop = StopSignal::new();
    stop.stop();
    let (code, out, err) = start_in(&cfg, stop);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "[ORCHESTRA] Agent Orchestra Conductor started (watching ['.', 'src\\'s'])...\n"
    );
    assert_eq!(err, "");
    let cursor = fs::read_to_string(temp.0.join(".orchestra").join("daemon_cursor.json")).unwrap();
    assert_eq!(cursor, "{\"offset\": 0}");

    // Go's pyList(nil) is []. A fresh workspace: re-taking the lock the first call
    // just released can fail while another test is starting a process, because the
    // child holds a copy of the lock file's descriptor until it runs its program (Go's
    // fork has the same window).
    let temp = TempDir::new("start-no-paths");
    let cfg = Config {
        workspace_root: temp.text(),
        watch_paths: None,
        ..Config::default()
    };
    let stop = StopSignal::new();
    stop.stop();
    let (code, out, err) = start_in(&cfg, stop);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        "[ORCHESTRA] Agent Orchestra Conductor started (watching [])...\n"
    );
}

/// Go: when another daemon runs on the workspace, `cmdStart` prints the started line,
/// then `[FAILED] Another Orchestra daemon is already running in this workspace.` from
/// `d.Start`, and returns 1 at once (Go PR #41).
#[test]
fn start_reports_a_daemon_already_running() {
    let temp = TempDir::new("start-running");
    let cfg = Config {
        workspace_root: temp.text(),
        watch_paths: Some(vec![".".to_owned()]),
        ..Config::default()
    };
    let dir = temp.0.join(".orchestra");
    fs::create_dir_all(&dir).unwrap();
    let held = orchestra_platform::lock::DaemonLock::take(&dir).unwrap();
    // Stopped only after 5 s, so a daemon that ignores the lock ends the test too.
    let stop = StopSignal::new();
    let later = stop.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        later.stop();
    });
    let (code, out, err) = start_in(&cfg, stop);
    drop(held);
    assert_eq!(code, 1);
    assert_eq!(
        out,
        "[ORCHESTRA] Agent Orchestra Conductor started (watching ['.'])...\n"
    );
    assert_eq!(
        err,
        "[FAILED] Another Orchestra daemon is already running in this workspace.\n"
    );
    assert!(
        !dir.join("daemon_cursor.json").exists(),
        "the cursor was saved before the lock"
    );
}

/// Go: `[FAILED] <err>` and 1 when `daemon.New` fails, before the started line.
#[test]
fn start_reports_a_daemon_that_cannot_open() {
    let temp = TempDir::new("start-fail");
    fs::write(temp.0.join("file"), "").unwrap();
    let cfg = Config {
        workspace_root: temp.text(),
        orchestra_dir: "file/sub".to_owned(),
        ..Config::default()
    };
    let (code, out, err) = start_in(&cfg, StopSignal::new());
    assert_eq!(code, 1);
    assert_eq!(out, "");
    assert!(err.starts_with("[FAILED] mkdir "), "{err}");
    assert!(err.ends_with('\n'), "{err}");
}
