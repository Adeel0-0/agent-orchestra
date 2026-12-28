//! Each test names the Go test in `internal/openrouter` (`client_test.go`) it matches. The
//! real prompt is run on a terminal in `tests/program/test_program.py`. Nothing here reaches a keyring.

use super::*;

fn run(
    read: Result<&str, PromptError>,
    set: impl FnOnce(&str) -> Result<(), KeyError> + Send + 'static,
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
    let (saved, key) = channel();
    let ran = run(Ok("sk-typed"), move |key| {
        saved.send(key.to_owned()).unwrap();
        Ok(())
    });
    assert_eq!(key.recv().unwrap(), "sk-typed");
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

/// Ctrl+C ends the command while a keyring that waits for the user is asked.
#[test]
fn ctrl_c_ends_a_save_that_hangs() {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let stop = StopSignal::new();
    let mut io = Io {
        out: &mut out,
        err: &mut err,
        stop: stop.clone(),
        catch_interrupt: false,
    };
    let code = save(
        |_| Ok("sk-typed".to_owned()),
        move |_| {
            stop.stop();
            std::thread::sleep(Duration::from_secs(10));
            Ok(())
        },
        &mut io,
    );
    assert_eq!(
        (code, out.as_slice(), err.as_slice()),
        (130, &b""[..], &b""[..])
    );
}

/// Ctrl+C in the middle of a pasted key, or a signal just before Enter: the terminal drops
/// what came before it, so the line that still arrives is only a part of the key.
#[test]
fn a_signal_noticed_after_the_line_still_cancels() {
    let (typed, line) = channel();
    let cancelled = StopSignal::new();
    typed.send(Some("rest".to_owned())).unwrap();
    let late = cancelled.clone();
    let signal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        late.stop();
    });
    assert_eq!(
        wait_for_line(&line, &cancelled),
        Err(PromptError::Cancelled)
    );
    signal.join().unwrap();

    typed.send(Some("sk-typed".to_owned())).unwrap();
    assert_eq!(
        wait_for_line(&line, &StopSignal::new()).as_deref(),
        Ok("sk-typed")
    );
}
