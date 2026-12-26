# Agent Orchestra project rules (override ECC)

These rules are specific to this repository. Where they conflict with the
vendored ECC rules in `.claude/rules/ecc/`, **this file wins**. ECC is a
general toolkit; Agent Orchestra has its own design and owner decisions.

## Read first

- `CHECKPOINT.md` is the durable task ledger and recovery record. Read it
  before editing, follow its ownership and owner-decision notes, and update it
  after each bounded milestone. ECC's own `/checkpoint` command is not
  installed here on purpose.
- `docs/PLAN.md` is the product plan. Use `/ecc-plan` or the `planner` agent
  to plan *within* it, not to replace it.

## Dependencies

- The backend is Go (module `github.com/Adeel0-0/agent-orchestra`, `go 1.22` in
  go.mod). The Python implementation was removed on 2026-11-23 after the Go port
  reached parity; `scripts/*.py` are only example pipeline hooks.
- Approved modules (owner, 2026-11-23): the Go standard library,
  `golang.org/x/sys`, `github.com/fsnotify/fsnotify`, `modernc.org/sqlite`,
  `github.com/coder/websocket`, `github.com/zalando/go-keyring`. Pin versions that
  keep `go 1.22`. Do not add any other module (including `golang.org/x/term` or
  helpers that only appear as indirect dependencies) without the owner's OK.
- The UI in `web/` (React/TypeScript) keeps its own npm dependencies; ask before
  adding new ones there too.
- ECC's "search registries and adopt a library first" step does not apply to
  the core engine. Mention a candidate library to the owner instead of adding
  it.

## Rust (migration in progress)

The backend is moving from Go to Rust in small, parity-tested steps. Go stays the
shipping program until the owner approves the switch. The plan is kept outside the
repository; `CHECKPOINT.md` records its decisions and the current step.

- **Go reference:** compare Rust with the Go commit named in `CHECKPOINT.md`
  (`1cfc8b4` as of 2026-12-09). Which program gets a fix (owner, 2026-12-24):
  - **Security and data-loss bugs:** both, until the switch, because people use Go today.
    Go first, as its own change, then Rust, and the reference is updated.
  - **Other bugs:** Rust only. Add a `PORTING.md` row for the difference; it needs no
    separate approval.
- **Copy Go's behavior exactly**, including its quirks. Never guess what Go does:
  test it. Any difference must be listed in `PORTING.md` and approved by the owner
  (the fix of an ordinary bug, above, counts as approved). Ask when it is not clear
  whether something is a bug or a quirk to copy.
- **Crates:** each crate needs the owner's approval before it is added. Approved:
  `serde` (with `derive`), `serde_json` and `getrandom`; for `orchestra-platform`
  only, `windows-sys` (Windows) and `rustix` (Linux and macOS), with the features
  listed in its `Cargo.toml` (including `Win32_Security_Credentials`, 2026-12-04, and
  `Win32_System_Console` for the Ctrl+C handler, owner, 2026-12-08, PR 2F, and
  `Win32_Networking_WinSock` for the app listener, owner, 2026-12-09, PR 3A, and
  rustix's `termios` to hide the key typed at `openrouter-key`, owner, 2026-12-24);
  `secret-service` `=6.0.0` (Linux only, `default-features = false`, feature
  `crypto-rust` because the crate needs one to compile, and `rt-default`, zbus's own
  runtime, without which it can't connect; plain session, blocking API; 2026-12-04);
  and for `orchestra` only, `rusqlite` `=0.43.0` with default features off and only
  `bundled` (owner, 2026-12-04, PR 1C). macOS keys use `/usr/bin/security`, not a
  crate. A new feature needs approval too. When asking, give the purpose,
  exact version, features, license, supported Rust version, indirect crates and
  alternatives. Turn off features that aren't needed. `Cargo.lock` is committed.
  Approved on 2026-12-04 (PR 1E), as a dev-dependency of `crates/orchestra` until the
  app needs it: `ureq = { version = "=3.5.2", default-features = false,
  features = ["rustls", "platform-verifier"] }`. Approved on 2026-12-11 (PR 3C-4) as a
  normal dependency of `crates/orchestra` only, with the same version and features, for
  the OpenRouter HTTPS transport.
  Approved on 2026-12-05 (PR 2E), as a normal dependency of `crates/orchestra` only:
  `notify = { version = "=9.0.0" }` with its default features, which are only
  `macos_fsevent` (FSEvents on macOS); license CC0-1.0. No debouncer crates and no other
  features.
  Approved on 2026-12-09 (Phase 3), as normal dependencies of `crates/orchestra` only,
  for the app server: `axum = { version = "=0.8.9", default-features = false,
  features = ["http1", "tokio", "ws"] }` and `tokio = { version = "=1.54.1",
  default-features = false, features = ["rt-multi-thread", "net", "time", "sync",
  "signal", "io-util"] }`. Existing blocking modules stay blocking and are called through
  `spawn_blocking`; the runtime is built with `tokio::runtime::Builder`, not
  `#[tokio::main]`. Any other crate or feature (`tower-http`, `serde_urlencoded`,
  tokio `macros`, ...) needs the owner's OK.
  Disclosed with that approval (2026-12-09, PR 3A): the two bring 69 crates in all
  (counting themselves), 39 of them new to `Cargo.lock`. Among them: `hyper`,
  `hyper-util`, `axum-core`, `tower`, `matchit`, `mime`, `tokio-macros` (tokio's
  `macros` feature is switched on by axum's `tokio` feature and by `hyper-util`, not by
  us), `tungstenite` and `tokio-tungstenite` with `sha1`, `base64`, `data-encoding` and
  `rand` 0.9 (`rand_chacha`, `rand_core`, `ppv-lite86`, `zerocopy`, `zerocopy-derive`)
  for `ws`, `socket2`, `mio` and `signal-hook-registry`. This is a disclosure, not a new
  approval: the list is `cargo tree -p axum -p tokio -e normal --target all`.
  Approved on 2026-12-27 for the desktop window, as dependencies of `desktop/` only (a
  workspace of its own with its own `Cargo.lock`): `tauri` `=2.13.1` with default features
  off and `wry`, `x11`, `tray-icon` and `image-png`; `tauri-plugin-dialog` `=2.9.0` with
  default features off and `xdg-portal`; `tauri-plugin-single-instance` `=2.5.5`; and
  `tauri-build` `=2.8.1` with default features off, for its build script. They bring about
  185 more crates on Windows, five of them MPL-2.0. Other Tauri plugins (updater,
  notification, window state, ...) need the owner's OK. The page gets no Tauri
  permissions or commands without a security review.
- **Toolchain:** `rust-toolchain.toml` pins the Rust version. Don't change it without
  the owner's OK.
- **Layout:** a workspace at the repository root, with `crates/orchestra` (the app)
  and `crates/orchestra-platform` (operating system calls). Add another crate only
  when it has a second user or needs a separate build. Don't name source folders
  `lib/`, `build/` or `dist/`: Git ignores those names here.
- **Unsafe code:** `crates/orchestra` uses `#![forbid(unsafe_code)]`. Our own `unsafe`
  code is allowed only in `orchestra-platform`, and every `unsafe` block needs a
  `// SAFETY:` comment saying why it is sound (clippy checks this). The workspace
  denies `unsafe_code`; only the Windows modules of `orchestra-platform` allow it
  (owner, 2026-12-03), plus one Unix module, `process/unix/session.rs`, for a single
  `setsid` call in `pre_exec` so model-run commands get their own session as in Go
  (owner, 2026-12-11, PR 3C-3), and `signals/apple.rs`, for a single `sigaction` call that
  only asks macOS whether a signal is ignored (owner, 2026-12-26). Allowing it anywhere
  else needs the owner's OK.
- **Errors:** use typed errors. Don't call `unwrap()` or `expect()` on input, files or
  network data. Don't hold a lock across `.await` unless it is needed and explained.
- **Secrets:** the same rules as Go. Keys live only in the OS keyring, never in the
  repository, `.env` files or command arguments, and are never printed or logged. Never
  log the launch token or put it in a URL. Tests use fake keys and a test-only keyring
  service name, never the owner's real key.
- **Security review:** run the `security-reviewer` agent for Rust changes to locks,
  process groups and cleanup, file and shell tools, keys and credentials, and the local
  server, the same as for Go. Each Rust PR also gets a Rust review.
- **Checks for every Rust PR**, in addition to the Go and UI checks below:
  `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  `cargo test --workspace --locked`, and the comparison suite
  (`go test -count=1 ./tests/parity`). Set `PARITY_CANDIDATE_LOCKER` to the Rust lock
  holder for the lock tests, and `PARITY_REFERENCE`/`PARITY_CANDIDATE` once a Rust
  program exists. Report skipped tests by name. Checking that code
  compiles for another OS isn't enough: lock, process, key and path tests must run on
  the real OS (CI covers Windows and Linux). macOS tests were dropped from CI by the
  owner on 2026-12-09 because GitHub's hosted macOS runners kept cancelling jobs before
  they started: CI only builds and checks macOS (cross-checks from Linux, and real-Mac
  builds in `rust-builds.yml`). macOS-only behaviour is untested until a Mac runs it.
- **Tests:** write each test before its Rust code, linked to the Go test it matches.
  Never weaken a test or a comparison scenario to make Rust pass. Add a deliberately
  broken build for each new kind of mistake, and make sure the tests catch it.

## Tests and verification

- Tests use Go's `testing` package. Use ECC's testing skills for test design ideas
  only.
- Full check: `go vet ./...` and `go test ./...`. Also run `GOOS=linux go vet ./...`
  and `GOOS=darwin go vet ./...`: the project is Windows-first but must build on
  Linux and macOS. Expect a few symlink-privilege skips on Windows.
- UI: `cd web; npm run build` (outputs to `internal/webui/dist`, which the binary
  embeds), `npm test`, and `npx playwright test` (uses the Go fixture server
  `internal/app/uifixture`).
- Test first (RED, then GREEN) as ECC asks. Coverage is a target, not a gate.
- When the `verification-loop` skill shows npm/tsc/eslint commands for the
  backend, use `go vet ./...`, `go test ./...` and `git diff --check` instead.

## Secrets

- OpenRouter keys live in the OS keyring (`keyring`). Never store keys in the
  repository, in `.env` files, or in CLI arguments. Never print a key.
  Ignore ECC's `python-dotenv` example.
- Never log the app server's launch token, and never put it in a URL.

## Git

- Do not commit, push, rebase, reset, force-push or stash unless the owner
  asks. Ignore ECC's "Commit & Push" step as an automatic step.
- Conventional commit types from ECC are fine (`feat:`, `fix:`, ...).
- Ignore ECC's note about `includeCoAuthoredBy`. Attribution follows the
  harness and the owner's settings.

## Agents and commands

- Agents are installed here with bare names: `planner`, `architect`,
  `code-reviewer`, `python-reviewer`, `security-reviewer`, `tdd-guide`,
  `silent-failure-hunter`. They are **not** `ecc:`-prefixed. Agents that the
  ECC rules mention but that are not installed (for example `e2e-runner`,
  `build-error-resolver`, `doc-updater`) do not exist in this project.
- ECC says to run agents "proactively" or "immediately". Here that is a
  suggestion. Spawn a subagent when the owner asks for one or when the
  harness instructions allow it.
- Commands are prefixed `ecc-` so they don't collide with built-in commands:
  `/ecc-plan` and `/ecc-python-review`. For reviews, the built-in
  `/code-review` also works. The vendored files still mention their upstream
  names (`/plan`, `/python-review`) and some ECC commands that are not
  installed here (`/multi-plan`, `/plan-canvas`, `/plan-prd`, `/prp-*`,
  `/tdd`). Treat those mentions as absent.
- Run the `security-reviewer` agent for changes to `internal/tools/`
  (filesystem and shell tools), `internal/runner/` (process groups, stream.go
  and the cmd.exe argument guard), `internal/openrouter/` (client and
  credentials), and the local app server in `internal/app/`.

## Style notes

- ECC's immutability rule applies to new code where it fits Go; do not refactor
  existing code just for it.
- Printing to stdout/stderr is fine in `cmd/orchestra` and `internal/chat`, where
  it is the user interface. Elsewhere return errors or events instead.
- This is a Windows-first project that also runs on Linux and macOS. Use
  `path/filepath`, put OS-specific code behind build tags, and never build a shell
  string from user input. Prompts go to agent CLIs on stdin; see the cmd.exe
  metacharacter guard in `internal/runner/stream.go`.
