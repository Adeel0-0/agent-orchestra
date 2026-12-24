//! Go has no tests for these two commands. The expected texts were printed by Go's own
//! code; `TestDoctorMatches` and `TestModelsMatch` in `tests/parity` compare the programs.

use std::io::Cursor;
use std::time::Instant;

use super::*;
use crate::core::bus::StopSignal;
use crate::openrouter::{HttpRequest, HttpResponse, Transport, TransportError};

/// Runs `f` with its own output and returns the exit code, stdout and stderr.
fn run(stop: &StopSignal, f: impl FnOnce(&mut Io<'_>) -> i32) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = f(&mut Io {
        out: &mut out,
        err: &mut err,
        stop: stop.clone(),
        catch_interrupt: false,
    });
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (code, text(out), text(err))
}

fn health(name: &str, path: &str, version: &str, logged_in: Option<bool>, fix: &str) -> Health {
    Health {
        id: name.to_lowercase(),
        name: name.to_owned(),
        path: path.to_owned(),
        version: version.to_owned(),
        logged_in,
        fix: fix.to_owned(),
    }
}

/// Go: `cmdDoctor`'s text: every state, a missing version, and a name padded by characters.
#[test]
fn doctor_says_what_each_agent_needs() {
    let found = [
        health("Ready", "/bin/<ready>", "1.0 é", Some(true), ""),
        health("Out", "/bin/o", "2", Some(false), "out login"),
        health("Ünknown", "/bin/u", "", None, ""),
        health("None", "", "", None, "install & run"),
    ];
    let (code, out, err) = run(&StopSignal::new(), |io| doctor(&found, false, io));
    assert_eq!((code, err.as_str()), (0, ""));
    let gap = " ".repeat(30);
    assert_eq!(
        out,
        format!(
            "Ready                          ready\n{gap} 1.0 é\n\
             Out                            not logged in\n{gap} 2\n{gap} fix: out login\n\
             Ünknown                        installed (login not checkable; run it once to sign in)\n\
             None                           not installed\n{gap} fix: install & run\n"
        )
    );
}

/// Go: `doctorRow`: Python's key order, `null` for what isn't known, ASCII only.
#[test]
fn doctor_json_keeps_the_key_order() {
    let found = [
        health("Ünknown", "/bin/<u>", "", None, ""),
        health("Out", "/bin/o", "2", Some(false), "out login"),
    ];
    let (code, out, _) = run(&StopSignal::new(), |io| doctor(&found[1..], true, io));
    assert_eq!(code, 1, "nobody is ready");
    assert_eq!(
        out,
        "[\n  {\n    \"id\": \"out\",\n    \"name\": \"Out\",\n    \"path\": \"/bin/o\",\n    \
         \"version\": \"2\",\n    \"logged_in\": false,\n    \"fix\": \"out login\",\n    \
         \"ready\": false\n  }\n]\n"
    );
    let (code, out, _) = run(&StopSignal::new(), |io| doctor(&found, true, io));
    assert_eq!(code, 0, "an agent whose login can't be checked counts");
    assert!(
        out.contains(
            "\"name\": \"\\u00dcnknown\",\n    \"path\": \"/bin/<u>\",\n    \"version\": null,\n    \
             \"logged_in\": null,\n    \"fix\": null,\n    \"ready\": true\n"
        ),
        "{out}"
    );
}

/// Answers every request with one body, or not at all.
struct Fake(Option<&'static str>);

impl Transport for Fake {
    fn open(&self, ctx: &Context, _: HttpRequest) -> Result<HttpResponse, TransportError> {
        let Some(body) = self.0 else {
            let _ = ctx.wait_timeout(Duration::from_secs(10)); // so that a mistake fails, not hangs
            return Err(TransportError::Network);
        };
        Ok(HttpResponse {
            status: 200,
            retry_after: String::new(),
            body: Box::new(Cursor::new(body)),
        })
    }
}

/// `name` keeps the process-wide catalog cache apart from other tests.
fn client(name: &str, body: Option<&'static str>) -> Client {
    let mut client = Client::with_key(Arc::new(Fake(body)), "unused");
    client.base_url = format!("http://agents.invalid/{name}");
    client
}

const CATALOG: &str = r#"{"data": [
    {"id": "é/one", "context_length": 8192.0, "b": "<&>\u2028\n\u0001", "a": [1e3, null, {}], "supported_parameters": ["tools"]},
    {"id": "two", "context_length": null, "supported_parameters": ["tools"]},
    {"id": "three", "supported_parameters": ["tools"]},
    {"id": "four", "context_length": {"z": [1, null, true], "a": "x"}, "supported_parameters": ["tools"]},
    {"id": "no tools", "supported_parameters": []}]}"#;

/// Go: `cmdModels`' text, with numbers as OpenRouter wrote them.
#[test]
fn models_are_listed_with_their_context() {
    let client = client("text", Some(CATALOG));
    let (code, out, err) = run(&StopSignal::new(), |io| models(&client, false, io));
    assert_eq!((code, err.as_str()), (0, ""));
    let line = |id: &str, context: &str| format!("{id:<55} context: {context}\n");
    assert_eq!(
        out,
        [
            line("é/one", "8192.0"),
            line("two", "?"),
            line("three", "?"),
            line("four", "map[a:x z:[1 <nil> true]]"),
        ]
        .concat()
    );
}

/// Go: `players.DumpsJSON`: sorted keys, spaces, numbers as written, no HTML escapes.
#[test]
fn models_json_is_written_as_in_go() {
    let client = client("json", Some(CATALOG));
    let (code, out, _) = run(&StopSignal::new(), |io| models(&client, true, io));
    assert_eq!(code, 0);
    assert!(
        out.starts_with(
            r#"[{"a": [1e3, null, {}], "b": "<&>\u2028\n\u0001", "context_length": 8192.0, "id": "é/one", "supported_parameters": ["tools"]}, {"context_length": null, "id": "two", "#
        ),
        "{out}"
    );
    let empty = self::client("none", Some(r#"{"data": []}"#));
    let ran = run(&StopSignal::new(), |io| models(&empty, true, io));
    assert_eq!(ran, (0, "[]\n".to_owned(), String::new()));
}

#[test]
fn a_catalog_that_cannot_be_read_is_exit_2() {
    let client = client("broken", Some("{}"));
    let ran = run(&StopSignal::new(), |io| models(&client, false, io));
    let text = "Invalid OpenRouter model catalog.\n".to_owned();
    assert_eq!(ran, (2, String::new(), text));
}

/// Go: `signal.NotifyContext`: Ctrl+C ends a request that gets no answer.
#[test]
fn ctrl_c_ends_a_request_that_hangs() {
    let (client, stop) = (client("hang", None), StopSignal::new());
    let given = stop.clone();
    let user = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        given.stop();
    });
    let asked = Instant::now();
    let ran = run(&stop, |io| models(&client, false, io));
    user.join().unwrap();
    assert_eq!(ran, (2, String::new(), "context canceled\n".to_owned()));
    assert!(asked.elapsed() < Duration::from_secs(5));
}

/// A panic during the request must end the command, not leave it waiting for its thread.
#[test]
fn a_panic_during_the_request_does_not_hang() {
    struct Panics;
    impl Transport for Panics {
        fn open(&self, _: &Context, _: HttpRequest) -> Result<HttpResponse, TransportError> {
            panic!("made up");
        }
    }
    let (ended, end) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut client = Client::with_key(Arc::new(Panics), "unused");
        client.base_url = "http://agents.invalid/panics".to_owned();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(&StopSignal::new(), |io| models(&client, false, io))
        }));
        let _ = ended.send(result.is_err());
    });
    assert_eq!(end.recv_timeout(Duration::from_secs(10)), Ok(true));
}

/// The names lead to these commands: only Linux runs the real ones (`tests/parity`).
#[test]
fn doctor_and_models_are_wired_up() {
    use crate::cli::usage::{Action, COMMANDS};
    let action = |name: &str| COMMANDS.iter().find(|c| c.name == name).unwrap().action;
    assert!(matches!(action("doctor"), Action::Doctor));
    assert!(matches!(action("models"), Action::Models));
}
