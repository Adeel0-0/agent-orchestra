//! Each test names the Go test in `internal/config` it matches. The tables were printed
//! by Go 1.27.2 (`config.Load` and `config.Save` on Windows).

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A new empty temporary folder, removed when the test ends. Its path is cleaned like
/// Go's (`TMP` may use `/` on Windows).
struct TempDir(String);

impl TempDir {
    fn new() -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("orchestra-config-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(gopath::clean(Style::NATIVE, path.to_str().unwrap()))
    }

    fn path(&self) -> &str {
        &self.0
    }

    fn join(&self, name: &str) -> String {
        gopath::join(Style::NATIVE, &self.0, name)
    }

    fn write(&self, name: &str, body: &[u8]) {
        let path = self.join(name);
        fs::create_dir_all(gopath::dir(Style::NATIVE, &path)).unwrap();
        fs::write(path, body).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Loads `body` saved as `orchestra.json` in a new folder.
fn load_body(body: &[u8]) -> (TempDir, Result<Config, LoadError>) {
    let dir = TempDir::new();
    dir.write("orchestra.json", body);
    let loaded = load(dir.path());
    (dir, loaded)
}

/// Go: `TestDefaultsMatchPython`.
#[test]
fn defaults_match_python() {
    let cfg = Config::default();
    assert_eq!(cfg.debounce_ms, 400);
    assert_eq!(cfg.lock_lease_seconds, 1800);
    assert!(
        cfg.git.auto_push,
        "auto_push defaults to true (owner decision)"
    );
    assert_eq!(cfg.git.main_branch, "main");
    assert_eq!(cfg.git.commit_prefix, "chore(orchestra):");
    assert_eq!(cfg.ci.workflow_name, "backend-verification.yml");
    assert_eq!(cfg.pipeline.verify_command, None);
}

/// Go: `TestNoConfigFileUsesDefaultsAtRoot`.
#[test]
fn no_config_file_uses_defaults_at_root() {
    let dir = TempDir::new();
    let cfg = load(dir.path()).unwrap();
    assert_eq!(cfg.workspace_root, dir.path());
    assert_eq!(cfg.orchestra_dir, ".orchestra");
}

/// Go: `TestOmittedKeysKeepDefaultsAndUnknownKeysAreIgnored`. Go's strict validation
/// (phase 5) is halted, so unknown keys don't fail.
#[test]
fn omitted_keys_keep_defaults_and_unknown_keys_are_ignored() {
    let (_dir, loaded) = load_body(
        br#"{"git": {"auto_push": false, "auto_psuh": true}, "pipeline": {"verify_command": "npm test"}, "surprise": 1}"#,
    );
    let cfg = loaded.unwrap();
    assert!(!cfg.git.auto_push);
    assert!(cfg.git.auto_commit);
    assert_eq!(cfg.git.remote, "origin");
    assert_eq!(command_text(&cfg.pipeline.verify_command), "npm test");
    assert_eq!(cfg.debounce_ms, 400);
}

/// Go: `TestMalformedJSONFailsInsteadOfUsingDefaults`.
#[test]
fn malformed_json_fails_instead_of_using_defaults() {
    let (dir, loaded) = load_body(br#"{"git": {"auto_push": false,}"#);
    let text = loaded.unwrap_err().to_string();
    assert!(text.contains("orchestra.json"), "{text}");
    assert_eq!(
        text,
        format!(
            "{}: invalid JSON: invalid character '}}' looking for beginning of object key string",
            dir.join("orchestra.json")
        )
    );
}

/// Go: `TestNonObjectAndWrongTypesFail`.
#[test]
fn non_object_and_wrong_types_fail() {
    for body in [r#"[1, 2]"#, r#"{"git": 5}"#, r#"{"debounce_ms": "fast"}"#] {
        let (_dir, loaded) = load_body(body.as_bytes());
        assert!(loaded.is_err(), "{body} loaded without error");
    }
}

/// Go: `TestWorkspaceRootIsResolvedAgainstTheSearchedFolder`.
#[test]
fn workspace_root_is_resolved_against_the_searched_folder() {
    let (dir, loaded) = load_body(br#"{"workspace_root": ".."}"#);
    assert_eq!(
        loaded.unwrap().workspace_root,
        gopath::dir(Style::NATIVE, dir.path())
    );
}

/// Go: `TestDotOrchestraConfigIsFoundLast`.
#[test]
fn dot_orchestra_config_is_found_last() {
    let dir = TempDir::new();
    dir.write(
        &gopath::join(Style::NATIVE, ".orchestra", "config.json"),
        br#"{"lock_lease_seconds": 60}"#,
    );
    let cfg = load(dir.path()).unwrap();
    assert_eq!(cfg.lock_lease_seconds, 60);
    assert_eq!(cfg.workspace_root, dir.path());
}

/// Go: `TestYAMLConfigFailsClearly`.
#[test]
fn yaml_config_fails_clearly() {
    let dir = TempDir::new();
    dir.write("orchestra.yaml", b"git:\n  auto_push: false\n");
    let text = load(dir.path()).unwrap_err().to_string();
    assert_eq!(
        text,
        format!(
            "{}: YAML configuration is not supported by the Go binary; use orchestra.json",
            dir.join("orchestra.yaml")
        )
    );
}

/// Go: `TestSaveWritesPythonStyleJSONThatLoadsBack`.
#[test]
fn save_writes_python_style_json_that_loads_back() {
    let dir = TempDir::new();
    let path = dir.join("orchestra.json");
    save(&Config::default(), &path).unwrap();
    let data = fs::read_to_string(&path).unwrap();
    assert!(
        data.starts_with(
            "{\n  \"workspace_root\": \".\",\n  \"orchestra_dir\": \".orchestra\",\n  \"coordination_file\": null,"
        ),
        "unexpected layout:\n{data}"
    );
    let cfg = load(dir.path()).unwrap();
    assert_eq!(cfg.workspace_root, dir.path());
    assert_eq!(cfg.ignore_patterns.map(|p| p.len()), Some(9));
}

/// The whole file `Save` writes, with a nil `watch_paths` and a non-ASCII command, into
/// folders that don't exist yet.
#[test]
fn save_writes_exactly_what_go_writes() {
    let dir = TempDir::new();
    let cfg = Config {
        watch_paths: None,
        pipeline: Pipeline {
            verify_command: Some("a\u{e9}".to_owned()),
            ..Pipeline::default()
        },
        ..Config::default()
    };
    let path = gopath::join(
        Style::NATIVE,
        &dir.join("n"),
        &gopath::join(Style::NATIVE, "m", "c.json"),
    );
    save(&cfg, &path).unwrap();
    let want = "{\n  \"workspace_root\": \".\",\n  \"orchestra_dir\": \".orchestra\",\n  \"coordination_file\": null,\n  \"watch_paths\": null,\n  \"ignore_patterns\": [\n    \".git/*\",\n    \".orchestra/*\",\n    \"node_modules/*\",\n    \"__pycache__/*\",\n    \"*.pyc\",\n    \"*.log\",\n    \".next/*\",\n    \"dist/*\",\n    \"build/*\"\n  ],\n  \"debounce_ms\": 400,\n  \"lock_lease_seconds\": 1800,\n  \"git\": {\n    \"enabled\": true,\n    \"main_branch\": \"main\",\n    \"sync_branches\": [],\n    \"remote\": \"origin\",\n    \"auto_commit\": true,\n    \"auto_push\": true,\n    \"commit_prefix\": \"chore(orchestra):\"\n  },\n  \"ci\": {\n    \"enabled\": false,\n    \"provider\": \"github_actions\",\n    \"workflow_name\": \"backend-verification.yml\",\n    \"poll_interval_seconds\": 15,\n    \"timeout_seconds\": 600\n  },\n  \"pipeline\": {\n    \"verify_command\": \"a\\u00e9\",\n    \"pre_claim_command\": null,\n    \"post_sync_command\": null,\n    \"on_error_command\": null\n  }\n}";
    assert_eq!(fs::read_to_string(&path).unwrap(), want);
    // Saving again replaces the file.
    save(&Config::default(), &path).unwrap();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("\"watch_paths\": [\n    \".\"\n  ],")
    );
}

/// Go's error texts for `Save`, from `MkdirAll` and `os.WriteFile` (Windows messages).
#[test]
fn save_errors_match_go() {
    let dir = TempDir::new();
    let file = dir.join("file");
    dir.write("file", b"x");
    let inside_file = gopath::join(Style::NATIVE, &file, "x.json");
    let into_dir = save(&Config::default(), dir.path())
        .unwrap_err()
        .to_string();
    let empty = save(&Config::default(), "").unwrap_err().to_string();
    let under_file = save(&Config::default(), &inside_file)
        .unwrap_err()
        .to_string();
    assert!(
        into_dir.starts_with(&format!("open {}: ", dir.path())),
        "{into_dir}"
    );
    assert!(empty.starts_with("open : "), "{empty}");
    assert!(
        under_file.starts_with(&format!("mkdir {file}: ")),
        "{under_file}"
    );
    if cfg!(windows) {
        assert_eq!(into_dir, format!("open {}: is a directory", dir.path()));
        assert_eq!(empty, "open : The system cannot find the file specified.");
        assert_eq!(
            under_file,
            format!("mkdir {file}: The system cannot find the path specified.")
        );
    }
}

/// Go reads the candidates in order, skips folders, and doesn't fall back to the next
/// file when one fails.
#[test]
fn candidates_are_searched_in_go_order() {
    assert_eq!(
        candidates(),
        [
            "orchestra.json".to_owned(),
            "orchestra.yaml".to_owned(),
            "orchestra.yml".to_owned(),
            gopath::join(Style::NATIVE, ".orchestra", "config.json"),
        ]
    );
    let dir = TempDir::new();
    fs::create_dir_all(dir.join("orchestra.json")).unwrap();
    dir.write("orchestra.yml", b"x");
    let text = load(dir.path()).unwrap_err().to_string();
    assert_eq!(
        text,
        format!(
            "{}: YAML configuration is not supported by the Go binary; use orchestra.json",
            dir.join("orchestra.yml")
        )
    );
    let dir = TempDir::new();
    dir.write("orchestra.yaml", b"x");
    dir.write(
        &gopath::join(Style::NATIVE, ".orchestra", "config.json"),
        b"{}",
    );
    assert!(
        load(dir.path()).is_err(),
        "YAML comes before .orchestra/config.json"
    );
}

/// The searched folder is made absolute and cleaned, like Go's `filepath.Abs`.
#[test]
fn the_searched_folder_is_absolute_and_clean() {
    let current = load("").unwrap().workspace_root;
    assert_eq!(load(".").unwrap().workspace_root, current);
    assert!(gopath::is_abs(Style::NATIVE, &current), "{current}");
    if cfg!(windows) {
        // Elsewhere Go may report the current folder as `$PWD` names it.
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(current, gopath::clean(Style::NATIVE, cwd.to_str().unwrap()));
    }
    let dir = TempDir::new();
    fs::create_dir_all(dir.join("b")).unwrap();
    let sep = std::path::MAIN_SEPARATOR;
    let unclean = format!("{}{sep}a{sep}..{sep}b{sep}", dir.path());
    assert_eq!(load(&unclean).unwrap().workspace_root, dir.join("b"));
    let missing = dir.join("missing");
    assert_eq!(load(&missing).unwrap().workspace_root, missing);
    dir.write("file", b"x");
    let file = dir.join("file");
    if cfg!(windows) {
        // Windows reports a missing path, which Go treats as no file.
        assert_eq!(load(&file).unwrap().workspace_root, file);
    } else {
        // Elsewhere "not a directory" isn't "does not exist", so Go tries to read it.
        let text = load(&file).unwrap_err().to_string();
        let path = gopath::join(Style::NATIVE, &file, "orchestra.json");
        assert!(
            text.starts_with(&format!("{path}: open {path}: ")),
            "{text}"
        );
    }
}

/// `workspace_root` is joined to the searched folder unless Go calls it absolute.
#[test]
fn workspace_root_follows_go_path_rules() {
    type Want = Box<dyn Fn(&str) -> String>;
    let mut cases: Vec<(&str, Want)> = vec![
        (
            r#"{"workspace_root": null}"#,
            Box::new(|d: &str| d.to_owned()),
        ),
        (
            r#"{"workspace_root": ""}"#,
            Box::new(|d: &str| d.to_owned()),
        ),
        (
            r#"{"workspace_root": "sub/../other"}"#,
            Box::new(|d: &str| gopath::join(Style::NATIVE, d, "other")),
        ),
    ];
    if cfg!(windows) {
        cases.push((
            r#"{"workspace_root": "/abs/path"}"#,
            Box::new(|d: &str| format!("{d}\\abs\\path")),
        ));
        cases.push((
            r#"{"workspace_root": "C:\\abs"}"#,
            Box::new(|_: &str| "C:\\abs".to_owned()),
        ));
        cases.push((
            r#"{"workspace_root": "\\\\server\\share\\x"}"#,
            Box::new(|_: &str| "\\\\server\\share\\x".to_owned()),
        ));
        cases.push((
            r#"{"workspace_root": "C:rel"}"#,
            Box::new(|d: &str| format!("{d}\\C:rel")),
        ));
    } else {
        cases.push((
            r#"{"workspace_root": "/abs/path"}"#,
            Box::new(|_: &str| "/abs/path".to_owned()),
        ));
    }
    for (body, want) in cases {
        let (dir, loaded) = load_body(body.as_bytes());
        assert_eq!(loaded.unwrap().workspace_root, want(dir.path()), "{body}");
    }
}

/// Go's syntax check (`encoding/json` built on `encoding/json/v2` in Go 1.27): the text
/// after "<file>: invalid JSON: ".
#[test]
fn syntax_errors_match_go() {
    let deep = format!("{{\"x\":{}{}}}", "[".repeat(10_001), "]".repeat(10_001));
    let cases: Vec<(&[u8], &str)> = vec![
        (b"{} x", "invalid character 'x' after top-level value"),
        (b"", "unexpected end of JSON input"),
        (b"   ", "unexpected end of JSON input"),
        (
            "\u{feff}{}".as_bytes(),
            r"invalid character '\ufeff' looking for beginning of value",
        ),
        (
            br#"{"x": [1, 2,]}"#,
            "invalid character ']' looking for beginning of value",
        ),
        (
            br#"{"x": tru}"#,
            "invalid character '}' in literal true (expecting 'e')",
        ),
        (br#"{"x": "\q"}"#, r"invalid escape sequence `\q` in string"),
        (
            br#"{"x": "\u12g4"}"#,
            r"invalid escape sequence `\u12g4` in string",
        ),
        (
            br#"{"x": 01}"#,
            "invalid character '1' after object key:value pair",
        ),
        (br#"{"x": -}"#, "invalid character '}' in numeric literal"),
        (br#"{"x": 1.}"#, "invalid character '}' in numeric literal"),
        (br#"{"x": 1e}"#, "invalid character '}' in numeric literal"),
        (b"{\"x\": \"a\tb\"}", r"invalid character '\t' in string"),
        (br#"{"x" 1}"#, "invalid character '1' after object key"),
        (
            br#"{1: 2}"#,
            "invalid character '1' looking for beginning of object key string",
        ),
        (
            br#"{"x": 1 "y": 2}"#,
            "invalid character '\"' after object key:value pair",
        ),
        (br#"[1 2]"#, "invalid character '2' after array element"),
        (
            br#"{"x": nul}"#,
            "invalid character '}' in literal null (expecting 'l')",
        ),
        (
            br#"{"x": fals}"#,
            "invalid character '}' in literal false (expecting 'e')",
        ),
        (br#"{"x": "abc"#, "unexpected end of JSON input"),
        (br#"{"x": "#, "unexpected end of JSON input"),
        (b"{", "unexpected end of JSON input"),
        (br#"{"x""#, "unexpected end of JSON input"),
        (b"}", "invalid character '}' looking for beginning of value"),
        (
            br#"{"x": [}"#,
            "invalid character '}' looking for beginning of value",
        ),
        (
            br#"{"x": .5}"#,
            "invalid character '.' looking for beginning of value",
        ),
        (
            br#"{"x": +1}"#,
            "invalid character '+' looking for beginning of value",
        ),
        (
            br#"{"x": 1}}"#,
            "invalid character '}' after top-level value",
        ),
        (
            b"\x00",
            r"invalid character '\x00' looking for beginning of value",
        ),
        (
            br#"{"x": falsey}"#,
            "invalid character 'y' after object key:value pair",
        ),
        (
            br#"{"x": [1]]"#,
            "invalid character ']' after object key:value pair",
        ),
        (deep.as_bytes(), "exceeded max depth"),
        (
            br#"{"x": 1.5e+}"#,
            "invalid character '}' in numeric literal",
        ),
        (
            br#"{"x": -01}"#,
            "invalid character '1' after object key:value pair",
        ),
        (
            br#"{"x": 1e5x}"#,
            "invalid character 'x' after object key:value pair",
        ),
        (
            b"{\"x\": \x01}",
            r"invalid character '\x01' looking for beginning of value",
        ),
        (
            b"{\"x\": \xff}",
            r"invalid character '\xff' looking for beginning of value",
        ),
        (
            "{\"x\": é}".as_bytes(),
            "invalid character 'é' looking for beginning of value",
        ),
        (
            br#"{"x": '}"#,
            r"invalid character '\'' looking for beginning of value",
        ),
        (br#"{"x": "}"#, "unexpected end of JSON input"),
        (
            br#"{"x": \}"#,
            r"invalid character '\\' looking for beginning of value",
        ),
        (
            b"{\"x\": \xe2\x82}",
            r"invalid character '\xe2' looking for beginning of value",
        ),
        (
            b"{\"x\": \xe2\x82",
            r"invalid character '\xe2' looking for beginning of value",
        ),
        (
            br#"{"x": 1e400,}"#,
            "invalid character '}' looking for beginning of object key string",
        ),
        (
            br#"{"x": 1e400} x"#,
            "invalid character 'x' after top-level value",
        ),
        (
            br#"{"x": "\u00"}"#,
            r#"invalid escape sequence `\u00"}` in string"#,
        ),
        (
            br#"{"x": "\uD800\u"}"#,
            r#"invalid escape sequence `\u"}` in string"#,
        ),
        (br#"{"x": "\"#, "unexpected end of JSON input"),
        (br#"{"x": "\u12"#, "unexpected end of JSON input"),
        (br#"{"x": t"#, "unexpected end of JSON input"),
        (
            br#"{"x": tx}"#,
            "invalid character 'x' in literal true (expecting 'r')",
        ),
        (br#"{"x": -a}"#, "invalid character 'a' in numeric literal"),
        (br#"{"x": 1.a}"#, "invalid character 'a' in numeric literal"),
        (br#"{"x": 1ea}"#, "invalid character 'a' in numeric literal"),
        (
            br#"{"x": 1e+a}"#,
            "invalid character 'a' in numeric literal",
        ),
        (br#"{"x" "#, "unexpected end of JSON input"),
        (br#"{"x", 1}"#, "invalid character ',' after object key"),
        (
            br#"{,}"#,
            "invalid character ',' looking for beginning of object key string",
        ),
        (b"[", "unexpected end of JSON input"),
        (b"[1,", "unexpected end of JSON input"),
        (br#"{"x": 1,"#, "unexpected end of JSON input"),
        (br#"{"x": 1 "#, "unexpected end of JSON input"),
        (
            b"\x0b{}",
            r"invalid character '\v' looking for beginning of value",
        ),
        (
            br#"{"x": "a"b}"#,
            "invalid character 'b' after object key:value pair",
        ),
        (
            br#"{"x": 2} {}"#,
            "invalid character '{' after top-level value",
        ),
        (
            br#"{"x": 1e400, "y": "\q"}"#,
            r"invalid escape sequence `\q` in string",
        ),
        (
            br#"{"debounce_ms": 00}"#,
            "invalid character '0' after object key:value pair",
        ),
        (b"{\"x\": \"a\x00\"}", r"invalid character '\x00' in string"),
        (
            br#"{"x": "\u12 4"}"#,
            r#"invalid escape sequence "\\u12 4" in string"#,
        ),
        (
            b"{\"x\": \"\\u\xff123\"}",
            r#"invalid escape sequence "\\u\xff123" in string"#,
        ),
        (
            b"{\"x\": \"\\\xff\"}",
            r#"invalid escape sequence "\\\xff" in string"#,
        ),
        (
            br#"{"x": "\u1x"}"#,
            r#"invalid escape sequence `\u1x"}` in string"#,
        ),
        (
            b"{\"x\": \"\\u`12\"}",
            r#"invalid escape sequence "\\u`12\"" in string"#,
        ),
        (b"{\"x\": \"\xc3", "unexpected end of JSON input"),
        (br#"{"x": "\uD800\"#, "unexpected end of JSON input"),
        (br#"{"x": "\uD800\u"#, "unexpected end of JSON input"),
        (br#"{"x": "\uD800\uDC"#, "unexpected end of JSON input"),
        (br#"{"x": "\uD800\uD8"#, "unexpected end of JSON input"),
        (
            br#"{"x": "\uD800\uDZ"#,
            r"invalid escape sequence `\uDZ` in string",
        ),
        (br#"{"x": "\u"#, "unexpected end of JSON input"),
        (br#"{"x": "\uZ"#, r"invalid escape sequence `\uZ` in string"),
    ];
    for (body, want) in cases {
        let (dir, loaded) = load_body(body);
        let path = dir.join("orchestra.json");
        assert_eq!(
            loaded.unwrap_err().to_string(),
            format!("{path}: invalid JSON: {want}"),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
}

/// Numbers too large for `float64` fail Go's first read into `any`, with a path that Go
/// builds from a JSON Pointer.
#[test]
fn numbers_too_large_for_float64_fail_like_go() {
    let cases: Vec<(&[u8], &str)> = vec![
        (br#"{"a":1e400}"#, "Go struct field .a"),
        (br#"{"x": [1e400]}"#, ".x.0"),
        (br#"{"a.b": 1e400}"#, "Go struct field .a.b"),
        (br#"{"": 1e400}"#, ""),
        (br#"{"a~/": {"b": 1e400}}"#, "Go struct field .a~0~1.b"),
        (br#"{"x": 1e400, "x": 1}"#, "Go struct field .x"),
        (br#"{"debounce_ms": "x", "y": 1e400}"#, "Go struct field .y"),
        (br#"{"a": {"": 1e400}}"#, "Go struct field .a."),
        (br#"{"123": 1e400}"#, ".123"),
        (
            br#"{"a/b": [1, {"c~": 1e400}]}"#,
            "Go struct field .a~1b.1.c~0",
        ),
        (br#"{"x": [[[1e400]]]}"#, ".x.0.0.0"),
        (b"1e400", ""),
        (b"[1e400]", ".0"),
    ];
    for (body, into) in cases {
        let (dir, loaded) = load_body(body);
        let into = if into.is_empty() {
            "Go value".to_owned()
        } else {
            into.to_owned()
        };
        let number = String::from_utf8_lossy(body)
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .find(|part| part.contains("e400"))
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            loaded.unwrap_err().to_string(),
            format!(
                "{}: invalid JSON: json: cannot unmarshal number {number} into {into} of type float64",
                dir.join("orchestra.json")
            ),
            "{:?}",
            String::from_utf8_lossy(body)
        );
    }
    let others: Vec<(&[u8], &str)> = vec![
        (
            br#"{"x": [{"y": [0, -1e999]}]}"#,
            "number -1e999 into .x.0.y.1",
        ),
        (br#"{"x": 1E400}"#, "number 1E400 into Go struct field .x"),
        (br#"{"x": -1e400}"#, "number -1e400 into Go struct field .x"),
        (
            br#"{"ci": {"timeout_seconds": 1e400}}"#,
            "number 1e400 into Go struct field .ci.timeout_seconds",
        ),
    ];
    for (body, want) in others {
        let (dir, loaded) = load_body(body);
        assert_eq!(
            loaded.unwrap_err().to_string(),
            format!(
                "{}: invalid JSON: json: cannot unmarshal {want} of type float64",
                dir.join("orchestra.json")
            )
        );
    }
}

/// `top level must be an object`.
#[test]
fn a_top_level_that_is_not_an_object_fails_like_go() {
    for body in ["[1, 2]", "\"str\"", "null"] {
        let (dir, loaded) = load_body(body.as_bytes());
        assert_eq!(
            loaded.unwrap_err().to_string(),
            format!(
                "{}: top level must be an object",
                dir.join("orchestra.json")
            )
        );
    }
}

/// Go's second read, into the `Config` struct: the text after
/// "<file>: invalid configuration: json: cannot unmarshal ". The first error in the
/// file wins; keys match in any case, and the path uses them as written.
#[test]
fn type_errors_match_go() {
    let cases = [
        (
            r#"{"git": 5}"#,
            "number into Go struct field Config.git of type config.GitSync",
        ),
        (
            r#"{"debounce_ms": "fast"}"#,
            "string into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 1.5}"#,
            "number 1.5 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 1e3}"#,
            "number 1e3 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 99999999999999999999}"#,
            "number 99999999999999999999 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 9223372036854775808}"#,
            "number 9223372036854775808 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 1.0}"#,
            "number 1.0 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": -9223372036854775809}"#,
            "number -9223372036854775809 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 10E0}"#,
            "number 10E0 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 1e2}"#,
            "number 1e2 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 0.0}"#,
            "number 0.0 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": 1e-400}"#,
            "number 1e-400 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": -0.0}"#,
            "number -0.0 into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"watch_paths": [1]}"#,
            "number into Config.watch_paths.0 of type string",
        ),
        (
            r#"{"pipeline": {"verify_command": 5}}"#,
            "number into Go struct field Config.pipeline.verify_command of type string",
        ),
        (
            r#"{"git": {"auto_push": "yes"}}"#,
            "string into Go struct field Config.git.auto_push of type bool",
        ),
        (
            r#"{"debounce_ms": 1, "debounce_ms": "x"}"#,
            "string into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": "x", "lock_lease_seconds": true}"#,
            "string into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"git": {"auto_push": "x"}, "debounce_ms": "y"}"#,
            "string into Go struct field Config.git.auto_push of type bool",
        ),
        (
            r#"{"git": []}"#,
            "array into Go struct field Config.git of type config.GitSync",
        ),
        (
            r#"{"git": {"sync_branches": "main"}}"#,
            "string into Go struct field Config.git.sync_branches of type []string",
        ),
        (
            r#"{"watch_paths": {"a":1}}"#,
            "object into Go struct field Config.watch_paths of type []string",
        ),
        (
            r#"{"debounce_ms": true}"#,
            "bool into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"watch_paths": ["a", 1, "b"]}"#,
            "number into Config.watch_paths.1 of type string",
        ),
        (
            r#"{"pipeline": 3}"#,
            "number into Go struct field Config.pipeline of type config.Pipeline",
        ),
        (
            r#"{"pipeline": {"verify_command": ["x"]}}"#,
            "array into Go struct field Config.pipeline.verify_command of type string",
        ),
        (
            r#"{"ci": {"timeout_seconds": "1"}}"#,
            "string into Go struct field Config.ci.timeout_seconds of type int",
        ),
        (
            r#"{"ci": {"enabled": 0}}"#,
            "number into Go struct field Config.ci.enabled of type bool",
        ),
        (
            r#"{"git": {"sync_branches": [1, null, "x"]}}"#,
            "number into Config.git.sync_branches.0 of type string",
        ),
        (
            r#"{"coordination_file": 1}"#,
            "number into Go struct field Config.coordination_file of type string",
        ),
        (
            r#"{"watch_paths": "x"}"#,
            "string into Go struct field Config.watch_paths of type []string",
        ),
        (
            r#"{"git": "x"}"#,
            "string into Go struct field Config.git of type config.GitSync",
        ),
        (
            r#"{"git": true}"#,
            "bool into Go struct field Config.git of type config.GitSync",
        ),
        (
            r#"{"git": {"commit_prefix": {}}}"#,
            "object into Go struct field Config.git.commit_prefix of type string",
        ),
        (
            r#"{"debounce_ms": [1]}"#,
            "array into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"debounce_ms": {}}"#,
            "object into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"orchestra_dir": 5, "debounce_ms": "x"}"#,
            "number into Go struct field Config.orchestra_dir of type string",
        ),
        (
            r#"{"DEBOUNCE_MS": "x"}"#,
            "string into Go struct field Config.DEBOUNCE_MS of type int",
        ),
        (
            r#"{"Git": {"AUTO_PUSH": 1}}"#,
            "number into Go struct field Config.Git.AUTO_PUSH of type bool",
        ),
        (
            r#"{"watch_paths": [[1]]}"#,
            "array into Config.watch_paths.0 of type string",
        ),
        (
            r#"{"ignore_patterns": [1, "a"]}"#,
            "number into Config.ignore_patterns.0 of type string",
        ),
        (
            r#"{"ignore_patterns": ["a", 1]}"#,
            "number into Config.ignore_patterns.1 of type string",
        ),
        (
            r#"{"debounce_ms": "1"}"#,
            "string into Go struct field Config.debounce_ms of type int",
        ),
        (
            r#"{"watch_paths": [1, null]}"#,
            "number into Config.watch_paths.0 of type string",
        ),
    ];
    for (body, want) in cases {
        let (dir, loaded) = load_body(body.as_bytes());
        assert_eq!(
            loaded.unwrap_err().to_string(),
            format!(
                "{}: invalid configuration: json: cannot unmarshal {want}",
                dir.join("orchestra.json")
            ),
            "{body}"
        );
    }
}

fn strings(items: &[&str]) -> Option<Vec<String>> {
    Some(items.iter().map(|s| (*s).to_owned()).collect())
}

/// What Go's `json.Unmarshal` leaves in the defaults: `null` keeps a value but empties a
/// list or optional command, keys match in any case (including `ſ` for `s` and the Kelvin
/// sign for `k`), and a repeated key is applied again.
#[test]
fn loaded_values_match_go() {
    let defaults = Config::default();
    let ignore = defaults.ignore_patterns.clone().unwrap_or_default();
    type Check = Box<dyn Fn(&Config) -> bool>;
    let cases: Vec<(&[u8], Check)> = vec![
        (br#"{"watch_paths": ["a", null]}"#, Box::new(|c| c.watch_paths == strings(&["a", ""]))),
        (br#"{"watch_paths": null}"#, Box::new(|c| c.watch_paths.is_none())),
        (br#"{"git": null}"#, Box::new(|c| c.git == Config::default().git)),
        (br#"{"DEBOUNCE_MS": 5}"#, Box::new(|c| c.debounce_ms == 5)),
        (br#"{"Debounce_Ms": 5, "debounce_ms": 6}"#, Box::new(|c| c.debounce_ms == 6)),
        (br#"{"debounce_ms": 6, "Debounce_Ms": 5}"#, Box::new(|c| c.debounce_ms == 5)),
        (br#"{"pipeline": {"verify_command": null}}"#, Box::new(|c| c.pipeline.verify_command.is_none())),
        (br#"{"git": {"sync_branches": null}}"#, Box::new(|c| c.git.sync_branches.is_empty())),
        (br#"{"ci": {"poll_interval_seconds": -1}}"#, Box::new(|c| c.ci.poll_interval_seconds == -1)),
        (br#"{"coordination_file": "C.md"}"#, Box::new(|c| c.coordination_file.as_deref() == Some("C.md"))),
        (br#"{"debounce_ms": null}"#, Box::new(|c| c.debounce_ms == 400)),
        (br#"{"debounce_ms": -0}"#, Box::new(|c| c.debounce_ms == 0)),
        (br#"{"debounce_ms": 9223372036854775807}"#, Box::new(|c| c.debounce_ms == i64::MAX)),
        (br#"{"debounce_ms": -9223372036854775808}"#, Box::new(|c| c.debounce_ms == i64::MIN)),
        (br#"{"debounce_ms": -5}"#, Box::new(|c| c.debounce_ms == -5)),
        (br#"{"ignore_patterns": []}"#, Box::new(|c| c.ignore_patterns == Some(Vec::new()))),
        (br#"{"git": {"enabled": null}}"#, Box::new(|c| c.git.enabled)),
        (br#"{"Git": {"Auto_Push": false}}"#, Box::new(|c| !c.git.auto_push)),
        (b"{\"orchestra_dir\": \"a\xffb\"}", Box::new(|c| c.orchestra_dir == "a\u{fffd}b")),
        (br#"{"\u0064ebounce_ms": 5}"#, Box::new(|c| c.debounce_ms == 5)),
        ("{\"git\": {\"auto_pu\u{17f}h\": false}}".as_bytes(), Box::new(|c| !c.git.auto_push)),
        ("{\"loc\u{212a}_lease_seconds\": 7}".as_bytes(), Box::new(|c| c.lock_lease_seconds == 7)),
        (br#"{"debouncems": 5}"#, Box::new(|c| c.debounce_ms == 400)),
        (br#"{"debounce-ms": 5}"#, Box::new(|c| c.debounce_ms == 400)),
        (br#"{"debounce_ms ": 5}"#, Box::new(|c| c.debounce_ms == 400)),
        (br#"{"git": {"remote": "a"}, "git": null}"#, Box::new(|c| c.git.remote == "a")),
        (
            br#"{"pipeline": {"verify_command": "a"}, "pipeline": {}}"#,
            Box::new(|c| c.pipeline.verify_command.as_deref() == Some("a")),
        ),
        (br#"{"watch_paths": [null]}"#, Box::new(|c| c.watch_paths == strings(&["."]))),
        (br#"{"ignore_patterns": null}"#, Box::new(|c| c.ignore_patterns.is_none())),
        (
            br#"{"ci": {"provider": null, "enabled": true}}"#,
            Box::new(|c| c.ci.enabled && c.ci.provider == "github_actions"),
        ),
        (br#"{"Ci": {"Provider": "x"}}"#, Box::new(|c| c.ci.provider == "x")),
        (
            br#"{"pipeline": {"Verify_Command": "a", "verify_command": null}}"#,
            Box::new(|c| c.pipeline.verify_command.is_none()),
        ),
        (
            br#"{"git": {"sync_branches": ["a"]}, "git": {"remote": "up"}}"#,
            Box::new(|c| c.git.sync_branches == ["a"] && c.git.remote == "up"),
        ),
        (br#"{"watch_paths": ["a"], "watch_paths": []}"#, Box::new(|c| c.watch_paths == Some(Vec::new()))),
        (
            br#"{"orchestra_dir": "\ud83c\udfbb\udc00\ud800x"}"#,
            Box::new(|c| c.orchestra_dir == "\u{1f3bb}\u{fffd}\u{fffd}x"),
        ),
        // A list is read into the old one: `null` keeps what was there before.
        (
            br#"{"watch_paths": ["a","b"], "watch_paths": [null, null, null]}"#,
            Box::new(|c| c.watch_paths == strings(&["a", "b", ""])),
        ),
        (
            br#"{"watch_paths": ["a","b","c"], "watch_paths": [null, null, null, null, null]}"#,
            Box::new(|c| c.watch_paths == strings(&["a", "b", "c", "", ""])),
        ),
        (
            br#"{"watch_paths": ["a","b","c","d","e"], "watch_paths": [], "watch_paths": [null]}"#,
            Box::new(|c| c.watch_paths == strings(&[""])),
        ),
        (
            br#"{"git": {"sync_branches": ["a"]}, "git": {"sync_branches": [null, null]}}"#,
            Box::new(|c| c.git.sync_branches == ["a", ""]),
        ),
        (
            br#"{"watch_paths": ["a","b","c","d","e","f","g","h","i","j","k","l","m","n","o","p","q"], "watch_paths": [null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null]}"#,
            Box::new(|c| {
                let mut want: Vec<String> = "abcdefghijklmnopq".chars().map(String::from).collect();
                want.resize(35, String::new());
                c.watch_paths == Some(want)
            }),
        ),
    ];
    for (body, check) in cases {
        let (_dir, loaded) = load_body(body);
        let cfg = loaded.unwrap_or_else(|e| panic!("{:?}: {e}", String::from_utf8_lossy(body)));
        assert!(check(&cfg), "{:?}: {cfg:?}", String::from_utf8_lossy(body));
    }
    let (_dir, loaded) = load_body(
        br#"{"ignore_patterns": ["x"], "ignore_patterns": [null, null, null, null, null, null, null, null, null, null, null]}"#,
    );
    let mut want = ignore;
    want[0] = "x".to_owned();
    want.extend([String::new(), String::new()]);
    assert_eq!(loaded.unwrap().ignore_patterns, Some(want));
}

/// Text that Go accepts and ignores: unknown keys with any valid value, odd strings and
/// numbers, and whitespace around the value.
#[test]
fn ignored_text_loads_the_defaults() {
    let bodies: Vec<&[u8]> = vec![
        br#"{"x": "\ud800"}"#,
        br#"{"x": "\uDC00"}"#,
        br#"{"x": "\uD800\uD800"}"#,
        b"{\"x\": \"\xff\"}",
        b"{\"x\": \"\xc3\"}",
        br#"{"x": 1e-400}"#,
        br#"{"x": 123456789012345678901234567890}"#,
        br#"{"x": -0}"#,
        br#"{"x": 0e0}"#,
        b" \t\r\n{}",
        br#"{"x": 1}  "#,
        b"{\"x\" : 1 ,\n\"y\"\t:\r2}",
        b"{\"x\": \"\x7f\"}",
        "{\"x\": \"\u{2028}\"}".as_bytes(),
        br#"{"x": "\\"}"#,
    ];
    for body in bodies {
        let (dir, loaded) = load_body(body);
        let cfg = loaded.unwrap_or_else(|e| panic!("{:?}: {e}", String::from_utf8_lossy(body)));
        let want = Config {
            workspace_root: dir.path().to_owned(),
            ..Config::default()
        };
        assert_eq!(cfg, want, "{:?}", String::from_utf8_lossy(body));
    }
}

/// Go: `config.Str`.
#[test]
fn command_text_is_empty_when_unset() {
    assert_eq!(command_text(&None), "");
    assert_eq!(command_text(&Some("make".to_owned())), "make");
}
