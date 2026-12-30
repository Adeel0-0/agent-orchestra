use super::*;
use crate::runner::test_support::{TempDir, assert_never_written, example, serial};

const QUICK: Limits = Limits {
    time: Duration::from_secs(10),
    bytes: 64 * 1024,
};

/// A folder for `ask`, and the made-up program `examples/agent_helper.rs` with what it saw.
struct Fake {
    dir: TempDir,
    env: BTreeMap<String, String>,
}

impl Fake {
    fn new(mode: &str) -> Self {
        let dir = TempDir::new();
        let started = dir.join("started.txt").to_str().unwrap().to_owned();
        let env = BTreeMap::from([
            ("ORCHESTRA_AGENT_HELPER".to_owned(), mode.to_owned()),
            ("STARTED".to_owned(), started),
        ]);
        Self { dir, env }
    }

    /// One that answers: a word in the question, and the answer.
    fn answering(replies: &[(&str, &str)]) -> Self {
        let mut fake = Self::new("replay");
        let file = fake.dir.join("replies.txt");
        let lines: String = replies
            .iter()
            .map(|(word, reply)| format!("{word}\t{reply}\n"))
            .collect();
        std::fs::write(&file, lines).unwrap();
        fake.env
            .insert("REPLIES".to_owned(), file.to_str().unwrap().to_owned());
        fake
    }

    fn root(&self) -> PathBuf {
        self.dir.join("ask")
    }

    fn ask(&self, player: &str) -> Result<Vec<OfferedModel>, AskError> {
        self.ask_with(player, &Context::new(), QUICK)
    }

    fn ask_with(
        &self,
        player: &str,
        stop: &Context,
        limits: Limits,
    ) -> Result<Vec<OfferedModel>, AskError> {
        let _one = serial();
        let program = Program {
            path: example("agent_helper"),
            env: self.env.clone(),
        };
        ask(player, program, &self.root(), stop, limits)
    }

    /// What the program was started with: `cwd=...|HOME=...|...|arguments`.
    fn started(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("started.txt")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }
}

fn model(id: &str, name: &str, efforts: &[&str]) -> OfferedModel {
    OfferedModel {
        id: id.to_owned(),
        name: name.to_owned(),
        efforts: efforts.iter().map(|e| (*e).to_owned()).collect(),
        ..OfferedModel::default()
    }
}

const CLAUDE_ANSWER: &str = r#"{"type":"control_response","response":{"subtype":"success","request_id":"1","response":{"account":{"email":"someone@example.com","subscriptionType":"Claude Pro"},"models":[{"value":"default","displayName":"Default (recommended)","description":"Opus 5.6 · For complex work","supportedEffortLevels":["low","max","turbo","high"]},{"value":"claude-haiku-4-5","displayName":"Haiku 4.5","description":"Fastest","overflow":true}]}}}"#;

#[test]
fn claude_names_its_models() {
    let fake = Fake::answering(&[
        ("", r#"{"type":"system","subtype":"status"}"#),
        ("", "not JSON"),
        (
            "",
            r#"{"type":"control_response","response":{"request_id":"other","response":{"models":[]}}}"#,
        ),
        (r#""subtype":"initialize""#, CLAUDE_ANSWER),
    ]);
    let default = OfferedModel {
        about: "Opus 5.6 · For complex work".to_owned(),
        default: true,
        // In order, and without the one that Orchestra doesn't know.
        ..model("default", "Default (recommended)", &["low", "high", "max"])
    };
    let older = OfferedModel {
        about: "Fastest".to_owned(),
        more: true,
        ..model("claude-haiku-4-5", "Haiku 4.5", &[])
    };
    assert_eq!(fake.ask("claude"), Ok(vec![default, older]));
}

/// Nothing of the user or of a project: an empty folder of Orchestra's own, and the flags
/// that were tried with the real programs. A change here has to be tried with them again.
#[test]
fn the_programs_are_started_with_nothing_of_the_user() {
    let refused = r#"{"id":1,"error":{"message":"no"}}"#;
    let cases = [
        (
            "claude",
            CLAUDE_ANSWER,
            "-p|--input-format|stream-json|--output-format|stream-json|--verbose|--no-session-persistence|--safe-mode|--strict-mcp-config|--setting-sources=|--tools=",
        ),
        (
            "codex",
            refused,
            "app-server|-c|features.plugins=false|-c|features.hooks=false|-c|features.apps=false",
        ),
        ("antigravity", "", "models"),
    ];
    for (player, reply, args) in cases {
        // Antigravity isn't asked anything: without a word it ends by itself.
        let word = if reply.is_empty() { "" } else { "initialize" };
        let fake = Fake::answering(&[(word, reply)]);
        let _ = fake.ask(player);
        let started = fake.started();
        assert_eq!(started.len(), 1, "{player}: started once: {started:?}");
        let root = fake.root();
        let line = &started[0];
        let cwd = line
            .strip_prefix("cwd=")
            .unwrap()
            .split('|')
            .next()
            .unwrap();
        assert_eq!(Path::new(cwd), root.join(player), "{player}");
        assert!(line.ends_with(&format!("|{args}")), "{player}: {line}");
        let ceiling = format!("|GIT_CEILING_DIRECTORIES={}|", root.display());
        assert!(line.contains(&ceiling), "{player}: {line}");
        let own_home = format!(
            "|HOME={0}|USERPROFILE={0}|",
            root.join("antigravity-home").display()
        );
        assert_eq!(line.contains(&own_home), player == "antigravity", "{line}");
        assert!(
            std::fs::read_dir(root.join(player))
                .unwrap()
                .next()
                .is_none()
        );
    }
}

const HELLO_REPLY: (&str, &str) = (r#""method":"initialize""#, r#"{"id":1,"result":{}}"#);
const SIGNED_IN: (&str, &str) = (
    "account/read",
    r#"{"id":2,"result":{"account":{"type":"chatgpt","email":"x@example.com"},"requiresOpenaiAuth":true}}"#,
);

#[test]
fn codex_names_its_models_page_by_page() {
    let fake = Fake::answering(&[
        HELLO_REPLY,
        (
            "",
            r#"{"method":"remoteControl/status/changed","params":{}}"#,
        ),
        ("", r#"{"id":3,"method":"a/request","params":{}}"#),
        SIGNED_IN,
        (
            r#""method":"model/list","params":{}"#,
            r#"{"id":3,"result":{"data":[{"id":"gpt-a","displayName":"GPT-A","description":"Work","isDefault":true,"hidden":false,"supportedReasoningEfforts":[{"reasoningEffort":"low"},{"reasoningEffort":"ultra"}],"defaultReasoningEffort":"low"},{"id":"gpt-h","displayName":"H","hidden":true}],"nextCursor":"p2"}}"#,
        ),
        (
            r#""params":{"cursor":"p2"}"#,
            r#"{"id":3,"result":{"data":[{"id":"gpt-b","displayName":"GPT-B","defaultReasoningEffort":"medium"}],"nextCursor":null}}"#,
        ),
    ]);
    let first = OfferedModel {
        about: "Work".to_owned(),
        default: true,
        default_effort: Some("low".to_owned()),
        ..model("gpt-a", "GPT-A", &["low", "ultra"])
    };
    // The second has no efforts, so its default isn't one of them.
    assert_eq!(
        fake.ask("codex"),
        Ok(vec![first, model("gpt-b", "GPT-B", &[])])
    );
}

#[test]
fn a_list_without_end_is_cut() {
    let page =
        r#"{"id":3,"result":{"data":[{"id":"gpt-a","displayName":"A"}],"nextCursor":"again"}}"#;
    let mut replies = vec![HELLO_REPLY, SIGNED_IN];
    replies.extend(std::iter::repeat_n(("model/list", page), MAX_PAGES + 5));
    assert_eq!(
        Fake::answering(&replies).ask("codex"),
        Ok(vec![model("gpt-a", "A", &[])])
    );
}

/// As Codex 0.166.0 and Claude Code 2.1.355 say it with an empty configuration folder.
#[test]
fn nobody_signed_in_is_said() {
    let codex = Fake::answering(&[
        HELLO_REPLY,
        (
            "account/read",
            r#"{"id":2,"result":{"account":null,"requiresOpenaiAuth":true}}"#,
        ),
    ]);
    assert_eq!(codex.ask("codex"), Err(AskError::SignedOut));
    let claude = Fake::answering(&[(
        "initialize",
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"1","response":{"account":{"tokenSource":"none","apiProvider":"firstParty"},"models":[{"value":"default","displayName":"Default"}]}}}"#,
    )]);
    assert_eq!(claude.ask("claude"), Err(AskError::SignedOut));
}

/// An own model provider needs no account, and an older Codex doesn't know the question.
#[test]
fn codex_without_an_account_can_have_models() {
    let list = (
        "model/list",
        r#"{"id":3,"result":{"data":[{"id":"m","displayName":"M"}]}}"#,
    );
    for account in [
        r#"{"id":2,"result":{"account":null,"requiresOpenaiAuth":false}}"#,
        r#"{"id":2,"error":{"code":-32600,"message":"unknown method"}}"#,
    ] {
        let fake = Fake::answering(&[HELLO_REPLY, ("account/read", account), list]);
        assert_eq!(
            fake.ask("codex"),
            Ok(vec![model("m", "M", &[])]),
            "{account}"
        );
    }
}

#[test]
fn an_error_is_passed_on() {
    let codex = Fake::answering(&[
        HELLO_REPLY,
        SIGNED_IN,
        (
            "model/list",
            r#"{"id":3,"error":{"message":"no\nnetwork"}}"#,
        ),
    ]);
    assert_eq!(
        codex.ask("codex"),
        Err(AskError::Refused("no network".to_owned()))
    );
    let claude = Fake::answering(&[(
        "initialize",
        r#"{"type":"control_response","response":{"subtype":"error","request_id":"1","error":"bad"}}"#,
    )]);
    assert_eq!(
        claude.ask("claude"),
        Err(AskError::Refused("bad".to_owned()))
    );
}

/// An older Claude Code doesn't know `--safe-mode`: it ends before it reads anything.
#[test]
fn a_program_that_ends_gives_its_last_words() {
    for player in ["claude", "codex", "antigravity"] {
        assert_eq!(
            Fake::new("fail").ask(player),
            Err(AskError::Ended(
                "error: unknown option '--safe-mode'".to_owned()
            )),
            "{player}"
        );
    }
}

/// As `agy models` prints it.
#[test]
fn antigravity_names_its_models_by_effort() {
    let fake = Fake::answering(&[
        ("", "gemini-helium-high\tGemini Helium (High)"),
        ("", "gemini-helium-xhigh\tGemini Helium (XHigh)"),
        ("", "gemini-helium-low\tGemini Helium (Low)"),
        ("", "sonnet-thinking\tSonnet (Thinking)"),
        ("", "odd-high\tOdd (Low)"),
        ("", "-high\tNothing (High)"),
        ("", "some words"),
    ]);
    assert_eq!(
        fake.ask("antigravity"),
        Ok(vec![
            OfferedModel {
                needs_effort: true,
                ..model("gemini-helium", "Gemini Helium", &["low", "high", "xhigh"])
            },
            model("sonnet-thinking", "Sonnet (Thinking)", &[]),
            model("odd-high", "Odd (Low)", &[]),
        ])
    );
    let signed_out = Fake::answering(&[("", "Please sign in to view available models.")]);
    assert_eq!(
        signed_out.ask("antigravity"),
        Err(AskError::Ended(
            "Please sign in to view available models.".to_owned()
        ))
    );
}

/// A program that doesn't answer is ended with everything it started.
#[test]
fn a_silent_program_is_stopped_with_its_children() {
    let mut fake = Fake::new("silent");
    let marker = fake.dir.join("alive.txt");
    fake.env
        .insert("MARKER".to_owned(), marker.to_str().unwrap().to_owned());
    let limits = Limits {
        time: Duration::from_millis(1500),
        ..QUICK
    };
    let begun = Instant::now();
    let answer = fake.ask_with("claude", &Context::new(), limits);
    assert_eq!(answer, Err(AskError::TimeOut(limits.time)));
    assert!(
        begun.elapsed() < Duration::from_secs(8),
        "{:?}",
        begun.elapsed()
    );
    assert_eq!(fake.started().len(), 1);
    assert_never_written(&marker, Duration::from_secs(4), "a child went on");
}

#[test]
fn closing_orchestra_stops_the_program() {
    let fake = Fake::new("silent");
    let stop = Context::new();
    let (soon, begun) = (stop.clone(), Instant::now());
    let waiter = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        soon.cancel();
    });
    let long = Limits {
        time: Duration::from_secs(60),
        ..QUICK
    };
    assert_eq!(fake.ask_with("codex", &stop, long), Err(AskError::Stopped));
    assert!(begun.elapsed() < Duration::from_secs(8));
    waiter.join().unwrap();
}

#[test]
fn a_program_that_floods_is_stopped() {
    for mode in ["flood-out", "flood-err"] {
        for player in ["claude", "antigravity"] {
            let begun = Instant::now();
            let answer = Fake::new(mode).ask(player);
            assert_eq!(answer, Err(AskError::TooMuch), "{mode} {player}");
            assert!(begun.elapsed() < Duration::from_secs(8), "{mode} {player}");
        }
    }
}

/// What lies in the folder would be a project's settings.
#[test]
fn only_an_empty_folder_of_our_own_is_used() {
    let fake = Fake::answering(&[("initialize", CLAUDE_ANSWER)]);
    let folder = fake.root().join("claude");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(".mcp.json"), "{}").unwrap();
    let Err(AskError::Folder(why)) = fake.ask("claude") else {
        panic!("a folder with settings was used");
    };
    assert!(why.contains("has to be empty"), "{why}");
    assert!(fake.started().is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_in_place_of_the_folder_is_refused() {
    let fake = Fake::answering(&[("initialize", CLAUDE_ANSWER)]);
    let elsewhere = fake.dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(fake.root()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fake.root().join("claude")).unwrap();
    assert!(matches!(fake.ask("claude"), Err(AskError::Folder(_))));
    assert!(fake.started().is_empty());
}

#[test]
fn a_missing_program_is_not_installed() {
    let dir = TempDir::new();
    let program = Program {
        path: "definitely-not-a-real-cli-xyz".to_owned(),
        env: BTreeMap::new(),
    };
    let answer = ask("claude", program, &dir.join("ask"), &Context::new(), QUICK);
    assert_eq!(answer, Err(AskError::NotInstalled));
    let spec = registry::get("claude").unwrap();
    assert_eq!(
        AskError::NotInstalled.words(&spec),
        "Claude Code is not installed. Install it with: npm install -g @anthropic-ai/claude-code"
    );
}

/// An agent's words are not trusted.
#[test]
fn only_sound_models_are_shown() {
    let named = |id: &str, name: &str| model(id, name, &[]);
    let models = sound_models(
        [
            named("good", "  Good\n\u{1b}[31m \u{202e}model  "),
            named("good", "again"),
            named("--dangerously-skip-permissions", "An option"),
            named("a\nb", "Two lines"),
            named(" padded", "Padded"),
            named("hid\u{200b}den", "Hidden"),
            named("", "Nothing"),
            named(&"x".repeat(257), "Long"),
            named("nameless", "\u{200b}"),
            named("wordy", &"w".repeat(500)),
        ]
        .into_iter(),
    );
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["good", "nameless", "wordy"]);
    assert_eq!(models[0].name, "Good [31m model");
    assert_eq!(models[1].name, "nameless");
    assert_eq!(models[2].name.chars().count(), MAX_NAME + 1);
}

#[test]
fn colors_are_left_out_of_an_error() {
    assert_eq!(without_colors("\u{1b}[2ma\u{1b}[0m b\u{1b}[1;31mc"), "a bc");
    assert_eq!(without_colors("a\u{1b}[31"), "a");
}
