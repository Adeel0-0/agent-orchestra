//! The environment of model-run commands (Go: `commandEnv`, `secretName`).

use std::ffi::OsString;

use crate::tools::paths::go_upper;

/// `vars` (the parent's environment) without secret-looking variables and without
/// `PYTHONIOENCODING`, then `PYTHONIOENCODING=utf-8` (Go: `commandEnv`). Windows'
/// per-drive folder entries (`=C:`) are kept as they are.
pub(in crate::tools) fn command_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    for (key, value) in vars {
        let name = key.to_string_lossy();
        if name.starts_with('=') {
            env.push((key, value));
            continue;
        }
        let upper = go_upper(&name);
        if secret_name(&upper) || upper == "PYTHONIOENCODING" {
            continue;
        }
        env.push((key, value));
    }
    env.push(("PYTHONIOENCODING".into(), "utf-8".into()));
    env
}

/// Whether an (upper-case) environment variable name looks like a credential, so it is
/// not passed to commands the model runs (Go: `secretName`; wider than Python's
/// `_KEY`/`_TOKEN`/`_SECRET` suffixes).
pub(in crate::tools) fn secret_name(upper: &str) -> bool {
    const SUFFIXES: [&str; 6] = [
        "_KEY",
        "_PAT",
        "_AUTH",
        "_CREDENTIAL",
        "_CREDENTIALS",
        "_PASSWD",
    ];
    const PARTS: [&str; 3] = ["TOKEN", "SECRET", "PASSWORD"];
    SUFFIXES.iter().any(|s| upper.ends_with(s)) || PARTS.iter().any(|p| upper.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go: `TestSecretLookingVariablesAreHidden`.
    #[test]
    fn secret_looking_variables_are_hidden() {
        for name in [
            "OPENAI_API_KEY",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "PGPASSWORD",
            "DB_PASSWORD",
            "GITLAB_PAT",
            "AZURE_CLIENT_SECRET_VALUE",
            "NPM_AUTH",
            "AWS_CREDENTIALS",
            "MY_PASSWD",
        ] {
            assert!(secret_name(name), "{name} would reach model-run commands");
        }
        for name in [
            "PATH",
            "HOME",
            "USERPROFILE",
            "GOPATH",
            "LANG",
            "KEYBOARD_LAYOUT",
        ] {
            assert!(!secret_name(name), "{name} was hidden but is not a secret");
        }
    }

    /// Go: `TestShellEnvironmentExcludesSecretSuffixes` (the environment part; the
    /// comparison suite runs a real command with these variables).
    #[test]
    fn the_command_environment_leaves_out_secrets() {
        let vars = [
            ("REVIEW_TEST_TOKEN", "do-not-inherit"),
            ("review_test_key", "do-not-inherit"),
            ("REVIEW_TEST_SECRET", "do-not-inherit"),
            ("REVIEW_PUBLIC", "visible"),
            ("=C:", "C:\\work"),
            ("PythonIOEncoding", "latin-1"),
            ("pa\u{17f}sword_hint", "the long s folds to S, as in Go"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let env = command_env(vars);
        let names: Vec<String> = env
            .iter()
            .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
            .collect();
        assert_eq!(
            names,
            [
                "REVIEW_PUBLIC=visible",
                "=C:=C:\\work",
                "PYTHONIOENCODING=utf-8"
            ]
        );
    }
}
