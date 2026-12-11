//! A fake OpenRouter for the client tests (Go: `fakeServer` in `client_test.go`): plain
//! HTTP on 127.0.0.1, one thread per connection, answers chosen by path and model.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::tools::{Arg, Args, decode};

/// One chat request the server received.
#[derive(Clone, Debug)]
pub(super) struct FakeRequest {
    pub(super) path: String,
    pub(super) auth: String,
    pub(super) body: Args,
}

#[derive(Default)]
struct State {
    posts: Mutex<Vec<FakeRequest>>,
    gets: Mutex<Vec<String>>,
    released: Mutex<bool>,
    release: Condvar,
    stop: AtomicBool,
}

impl State {
    /// Waits until the test ends or `limit` passes (Go: `<-f.release` or a timer).
    fn hang(&self, limit: Duration) {
        let released = self.released.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .release
            .wait_timeout_while(released, limit, |r| !*r)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// The running server; dropping it releases hanging answers and stops it.
pub(super) struct FakeServer {
    pub(super) url: String,
    state: Arc<State>,
}

impl FakeServer {
    pub(super) fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let state = Arc::new(State::default());
        let accepting = Arc::clone(&state);
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if accepting.stop.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let state = Arc::clone(&accepting);
                std::thread::spawn(move || {
                    let _ = serve(&state, conn);
                });
            }
        });
        Self { url, state }
    }

    /// The API base URL (Go: `f.api()`).
    pub(super) fn api(&self) -> String {
        format!("{}/api/v1", self.url)
    }

    pub(super) fn posts(&self) -> Vec<FakeRequest> {
        self.state
            .posts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn get_count(&self) -> usize {
        self.state
            .gets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        *self
            .state
            .released
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = true;
        self.state.release.notify_all();
        self.state.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees `stop`.
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
    }
}

const CATALOG: &str = r#"{"data": [{"id": "test/tools", "supported_parameters": ["tools"], "context_length": 8192},
    {"id": "test/plain", "supported_parameters": []}]}"#;
const PONG: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"pong\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn serve(state: &State, conn: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut out = conn;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let (mut length, mut auth) = (0usize, String::new());
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().unwrap_or(0),
                "authorization" => value.trim().clone_into(&mut auth),
                _ => {}
            }
        }
    }
    if method == "GET" {
        state
            .gets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(path.clone());
        if path == "/redirect/api/v1/models" {
            return out.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
        out.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        )?;
        out.flush()?;
        if path.starts_with("/hang/") {
            state.hang(Duration::from_secs(5));
        }
        write_chunk(&mut out, CATALOG)?;
        return out.write_all(b"0\r\n\r\n");
    }
    let mut raw = vec![0; length];
    reader.read_exact(&mut raw)?;
    let body = match decode(&raw) {
        Ok(Arg::Object(m)) => m,
        _ => Args::new(),
    };
    let model = match body.get("model") {
        Some(Arg::String(m)) => m.clone(),
        _ => String::new(),
    };
    let retries = {
        let mut posts = state.posts.lock().unwrap_or_else(PoisonError::into_inner);
        posts.push(FakeRequest { path, auth, body });
        posts
            .iter()
            .filter(|r| matches!(r.body.get("model"), Some(Arg::String(m)) if m == "test/retry"))
            .count()
    };
    if model == "test/http-error"
        || model == "test/retry-wait"
        || (model == "test/retry" && retries == 1)
    {
        let status = if model == "test/http-error" {
            "400 Bad Request"
        } else {
            "429 Too Many Requests"
        };
        let after = if model == "test/retry-wait" {
            "10"
        } else {
            "0"
        };
        let text = r#"{"error":{"message":"Unsupported parameter for test-key"}}"#;
        return out.write_all(
            format!(
                "HTTP/1.1 {status}\r\nRetry-After: {after}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            )
            .as_bytes(),
        );
    }
    out.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
    )?;
    match model.as_str() {
        "test/partial-error" => {
            write_chunk(
                &mut out,
                "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"},\"finish_reason\":null}]}\n\ndata: {\"error\":{\"code\":503,\"message\":\"unavailable\"}}\n\n",
            )?;
            return out.write_all(b"0\r\n\r\n");
        }
        "test/hang" => {
            write_chunk(
                &mut out,
                "data: {\"choices\":[{\"delta\":{\"content\":\"waiting\"},\"finish_reason\":null}]}\n\n",
            )?;
            out.flush()?;
            state.hang(Duration::from_secs(5));
        }
        _ => {}
    }
    write_chunk(&mut out, PONG)?;
    out.write_all(b"0\r\n\r\n")
}

fn write_chunk(out: &mut TcpStream, text: &str) -> std::io::Result<()> {
    write!(out, "{:x}\r\n{text}\r\n", text.len())
}
