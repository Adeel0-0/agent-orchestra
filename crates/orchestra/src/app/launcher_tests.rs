//! Each test names the Go test in `internal/app` (`live_test.go`) it matches.

use std::io::Read as _;
use std::net::TcpStream;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Instant;

use super::*;
use crate::app::test_dir::TestDir;

/// Output that a test can read while the server runs (Go: `syncBuffer`).
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Shared {
    fn text(&self) -> String {
        let data = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8(data.clone()).unwrap()
    }
}

impl io::Write for Shared {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn config(dir: &TestDir, web: Option<Web>) -> LaunchConfig {
    LaunchConfig {
        data_dir: dir.path().join("data").to_str().unwrap().to_owned(),
        web,
        ..LaunchConfig::default()
    }
}

/// Sends one request and returns the whole answer. `extra` holds whole header lines.
fn request(origin: &str, method: &str, path: &str, extra: &str, body: &str) -> String {
    let host = origin.strip_prefix("http://").unwrap();
    let mut conn = TcpStream::connect(host).unwrap();
    write!(
        conn,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: {}\r\n{extra}\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = Vec::new();
    conn.read_to_end(&mut answer).unwrap();
    String::from_utf8_lossy(&answer).into_owned()
}

/// Rust only: a program with a window brings its own folder dialog.
#[test]
fn a_window_can_bring_a_folder_dialog() {
    let dir = TestDir::new("launcher-picker");
    let mut cfg = config(&dir, Some(Web::embedded()));
    cfg.folder_picker = Some(Arc::new(|| Ok("/picked/folder".to_owned())));
    let running = start_runtime(cfg).unwrap();
    let auth = format!(
        "Authorization: Bearer {}\r\n",
        exchange(&running.bootstrap_url().unwrap())
    );
    let answer = request(&running.origin(), "GET", "/api/capabilities", &auth, "");
    assert!(answer.contains("\"native_folder_picker\":true"), "{answer}");
    running.stop().unwrap();
}

/// Trades the code in a bootstrap address for the launch token, as the page does.
fn exchange(url: &str) -> String {
    let (origin, nonce) = url.split_once("/#bootstrap=").unwrap();
    let headers = format!("Origin: {origin}\r\nContent-Type: application/json\r\n");
    let body = format!("{{\"nonce\":\"{nonce}\"}}");
    let answer = request(origin, "POST", "/api/bootstrap", &headers, &body);
    let (_, rest) = answer
        .split_once("\"token\":\"")
        .unwrap_or_else(|| panic!("exchange: {answer}"));
    rest.split('"').next().unwrap().to_owned()
}

/// Go: `TestLauncherRuntimeOwnsServerAndNonceNeverContainsAPIToken`.
#[test]
fn runtime_owns_server_and_nonce_never_contains_api_token() {
    let dir = TestDir::new("launcher-runtime");
    let running = start_runtime(config(&dir, Some(Web::embedded()))).unwrap();
    let origin = running.origin();
    let token = running.app().token().to_owned();
    let url = running.bootstrap_url().unwrap();
    assert!(!url.contains(&token));
    assert!(url.starts_with(&format!("{origin}/#bootstrap=")), "{url}");
    assert!(exchange(&url) == token, "the exchange gave another token");
    running.stop().unwrap();
    assert!(
        TcpStream::connect(origin.strip_prefix("http://").unwrap()).is_err(),
        "still accepting after stop"
    );
    // The data folder is free again.
    start_runtime(config(&dir, None)).unwrap().stop().unwrap();
}

/// Go: `TestLauncherServePrintsURLAndTokenAndServesAPIOnly`.
#[test]
fn serve_prints_url_and_token_and_serves_api_only() {
    let dir = TestDir::new("launcher-serve");
    let cfg = config(&dir, Some(Web::embedded()));
    let (out, stop) = (Shared::default(), StopSignal::new());
    let served = {
        let (mut out, stop) = (out.clone(), stop.clone());
        // `LaunchConfig` may hold a browser opener that can't change threads.
        let data_dir = cfg.data_dir;
        std::thread::spawn(move || {
            let cfg = LaunchConfig {
                data_dir,
                web: Some(Web::embedded()),
                ..LaunchConfig::default()
            };
            serve(cfg, &stop, &mut out).map_err(|err| err.to_string())
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !out.text().contains("This command serves the API only.") {
        assert!(Instant::now() < deadline, "no output: {:?}", out.text());
        std::thread::sleep(Duration::from_millis(10));
    }
    let text = out.text();
    let lines: Vec<&str> = text.lines().collect();
    let origin = lines[0].strip_prefix("Orchestra API: ").unwrap();
    let auth = lines[1];
    let token = auth.strip_prefix("Authorization: Bearer ").unwrap();
    assert!(origin.starts_with("http://127.0.0.1:") && token.len() >= 24);
    let projects = request(origin, "GET", "/api/projects", &format!("{auth}\r\n"), "");
    assert!(projects.starts_with("HTTP/1.1 200 "), "{projects}");
    let shell = request(origin, "GET", "/", "", "");
    assert!(shell.starts_with("HTTP/1.1 401 "), "UI in serve: {shell}");
    stop.stop();
    served.join().unwrap().unwrap();
}

/// Go: `TestLauncherRunUIOpensBrowserWithBootstrapURL`.
#[test]
fn run_ui_opens_browser_with_bootstrap_url() {
    let dir = TestDir::new("launcher-ui");
    let data_dir = config(&dir, None).data_dir;
    let (out, stop) = (Shared::default(), StopSignal::new());
    let (opened, urls) = mpsc::channel();
    let served = {
        let (mut out, stop) = (out.clone(), stop.clone());
        std::thread::spawn(move || {
            let cfg = LaunchConfig {
                data_dir,
                web: Some(Web::embedded()),
                open_browser: Some(Box::new(move |url| {
                    opened.send(url.to_owned()).map_err(io::Error::other)
                })),
                ..LaunchConfig::default()
            };
            run_ui(cfg, &stop, &mut out).map_err(|err| err.to_string())
        })
    };
    let url = urls.recv_timeout(Duration::from_secs(10)).unwrap();
    let origin = url.split("/#bootstrap=").next().unwrap();
    let shell = request(origin, "GET", "/", "", "");
    assert!(shell.starts_with("HTTP/1.1 200 "), "{shell}");
    let auth = format!("Authorization: Bearer {}\r\n", exchange(&url));
    let answer = request(origin, "GET", "/api/capabilities", &auth, "");
    assert!(
        answer.contains("\"native_folder_picker\":false"),
        "{answer}"
    );
    stop.stop();
    served.join().unwrap().unwrap();
    assert_eq!(
        out.text(),
        "Orchestra is open in your browser. Ctrl+C stops the local server.\n"
    );

    let err = run_ui(LaunchConfig::default(), &stop, &mut out.clone()).unwrap_err();
    assert!(matches!(err, LaunchError::UiAssetsMissing(_)), "{err:?}");
}

/// No Go test: the address is printed when no browser opens.
#[test]
fn run_ui_prints_the_address_when_no_browser_opens() {
    let dir = TestDir::new("launcher-no-browser");
    let mut cfg = config(&dir, Some(Web::embedded()));
    cfg.open_browser = Some(Box::new(|_| Err(io::Error::other("no browser here"))));
    let (mut out, stop) = (Shared::default(), StopSignal::new());
    stop.stop();
    run_ui(cfg, &stop, &mut out).unwrap();
    let text = out.text();
    assert!(
        text.starts_with(
            "Could not open a browser (no browser here). Open this address within 60 \
             seconds:\nhttp://127.0.0.1:"
        ),
        "{text}"
    );
    assert!(text.contains("/#bootstrap="), "{text}");
}

/// No Go test: a data folder another server uses is refused, and that server goes on.
#[test]
fn a_data_folder_in_use_is_refused() {
    let dir = TestDir::new("launcher-in-use");
    let first = start_runtime(config(&dir, None)).unwrap();
    let Err(err) = start_runtime(config(&dir, None)) else {
        panic!("two servers share a data folder");
    };
    assert!(
        matches!(err, LaunchError::Store(StoreError::Owned)),
        "{err:?}"
    );
    let answer = request(&first.origin(), "GET", "/api/projects", "", "");
    assert!(answer.starts_with("HTTP/1.1 401 "), "{answer}");
    first.stop().unwrap();
}
