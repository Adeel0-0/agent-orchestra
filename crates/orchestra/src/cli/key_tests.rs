//! Each test names the Go test in `internal/openrouter` (`client_test.go`) it matches. The
//! real prompt is run on a terminal in `tests/parity`. Nothing here reaches a keyring.

use super::*;
use crate::core::bus::StopSignal;

fn run(
    read: Result<&str, PromptError>,
    set: impl FnOnce(&str) -> Result<(), KeyError>,
) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = Io {
        out: &mut out,
        err: &mut err,
        stop: StopSignal::new(),
        catch_interrupt: false,
    };
    let code = save(|_| read.map(str::to_owned), set, &mut io);
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (code, text(out), text(err))
}

/// Go: `TestSaveKeyInteractive`, and `cmdOpenRouterKey`'s exit codes.
#[test]
fn save_key_interactive() {
    let mut saved = String::new();
    let ran = run(Ok("sk-typed"), |key| {
        key.clone_into(&mut saved);
        Ok(())
    });
    assert_eq!(saved, "sk-typed");
    let done = "OpenRouter key saved in the OS keyring.\n".to_owned();
    assert_eq!(ran, (0, done, String::new()));

    let never = |_: &str| -> Result<(), KeyError> { panic!("no key was typed") };
    assert_eq!(
        run(Err(PromptError::Cancelled), never),
        (130, String::new(), "Key setup cancelled.\n".to_owned())
    );
    let (code, out, err) = run(Err(PromptError::NotInteractive), never);
    assert_eq!((code, out.as_str()), (2, ""));
    assert_eq!(
        err,
        "Run orchestra openrouter-key in an interactive terminal; the key is entered hidden.\n"
    );
}

/// Go: `SetKey`'s errors, which never hold the key.
#[test]
fn a_key_that_cannot_be_saved_is_exit_2() {
    let (code, out, err) = run(Ok("sk-typed"), |_| Err(KeyError::Save));
    assert_eq!((code, out.as_str()), (2, ""));
    assert_eq!(
        err,
        "Unable to save the OpenRouter key in the OS keyring.\n"
    );
}
