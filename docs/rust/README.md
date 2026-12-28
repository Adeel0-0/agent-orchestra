# The move from Go to Rust

> **History.** Rust replaced Go on 2026-12-28 and the Go code was removed. Its last version is commit
> `f85da0c` on `main`. What follows was written during the move: paths such as `internal/`,
> `cmd/` and `tests/parity` are in that commit.

`CHECKPOINT.md` records the decisions, and `.claude/rules/agent-orchestra.md` has the rules for the
code.

## Go reference

Rust is compared with the Go commit that the newest entries of `CHECKPOINT.md` name (`4b05851`
on 2026-12-26). This list was written for
**`main` at `1cfc8b4`** (2026-12-09), which includes the agent cleanup fix (#19),
the comparison suite (#20), the Verify cleanup fix (#21), the Job Object fix (#23),
which refuses to start an agent that Windows won't put in a Job Object, the `.cmd`
guard fix (#24), which also checks names that end in spaces, dots or `.` segments, and
the transcript and keyring hardening (#29): transcript files are only named by plain hex
session ids and are never written through a link, and the macOS key line refuses line
breaks and NUL, and the `Run` cmd guard and git name fix (#36): `.cmd` and `.bat` programs
are refused unsafe arguments and paths on every start path, and git refuses remote and
branch names that start with `-`, `+` or `:`, or are empty, and the daemon lock and cursor fix
(#41): one daemon per workspace (an OS lock on `.orchestra/daemon.lock`), a cursor that is
not a small regular file or holds an offset outside the log starts at the end, a log that
shrinks doesn't replay old handoffs, and the cursor's temporary file is created fresh. If a later Go
fix changes the reference, record it in `CHECKPOINT.md`. The handoff fix (#58) is ported too:
a complete handoff publishes only the tree the agent released. So are the fixes that ask
before pushing where a session changed the remote (#59) and that publish one exact commit
(#63).

## Test checklist

[GO-TESTS.md](GO-TESTS.md) lists every Go test that Rust must match: **392 tests in 19
packages**. That count has 370 tests from `4a3bdd7`, plus 8 new tests for `model`, which
had none, 3 tests from the Job Object fix, 1 from the `.cmd` guard fix and 10 from the
transcript and keyring hardening. It also lists **40 table cases** run with `t.Run`.

- **Before Rust code:** fill in the **Rust test** column for that code's Go tests.
- **Platform-specific tests:** 7 only run on Linux or macOS. CI runs them on Linux; macOS tests left CI on 2026-12-09. 6
  were skipped on Windows: the five symlink tests need a permission Windows doesn't give
  by default. `TestSamePathTreatsShortAndLongWindowsNamesAsOne` is Windows-only and skips
  itself when short (8.3) names are off, so check that CI's Windows job really runs it.
- **To regenerate:** run `go test -json ./...`, then the script described in
  `CHECKPOINT.md`. Generated counts come from the Windows run.

## Comparison suite

The `tests/parity` suite compares the finished Go and Rust programs. Its README has the
rules. Phase 0 added escaped JSON text to the `text in payloads` scenario, such as
`\u00e9`, `\u2028` and a surrogate pair. An editing tool had turned some of the
original escapes into plain characters, so reading escapes wasn't being tested.

## PR 1A: locks

The Rust workspace is at the repository root: `Cargo.toml`, `Cargo.lock`,
`rust-toolchain.toml` (Rust 1.100.1), `crates/orchestra` and `crates/orchestra-platform`.
The two OS locks are in `crates/orchestra-platform/src/lock.rs`. They use the standard
library with no new crates and no `unsafe` code. [PORTING.md](PORTING.md) lists the
approved differences. CI runs the Rust checks on Windows and Linux (macOS until 2026-12-09), compares the Go
and Rust lock holders on each system, and fails if any of the 4 lock tests didn't run.

## PR 1B: processes

`crates/orchestra-platform` now starts a command in its own process group (a Job Object
on Windows) and stops the whole tree: `proctree.rs` (stop and confirm), `process.rs`
(start in a group), `find.rs` (Go's program search and the `.cmd` argument guard),
`gopath.rs` (Go's path rules) and `text.rs` (Go's error text). It uses two approved
crates, `windows-sys` and `rustix`, and `unsafe` code only in its Windows modules.

The comparison suite runs a Go and a Rust **process tool** (`tests/parity/proctool`
and the `proc_tool` example) through the same program searches, `.cmd` guard cases and
process trees, and CI requires all 3 tests to pass on each system. Broken Go builds
prove that the tests catch mistakes. On Windows, closing the Job Object stops anything
left in it, so a stop that is claimed but not checked can't be seen from outside there.
That mistake is checked on Linux and macOS, and Windows checks a job that lets processes
leave it instead.

## PR 1E: builds

`crates/orchestra/examples/build_probe.rs` opens a temporary SQLite database (WAL,
`foreign_keys`, `busy_timeout`, non-ASCII text) and makes one HTTPS request to
`https://example.com` with rustls and the operating system's certificate verifier. It
prints `sqlite <version>` and `tls ok <status>`; `--offline` skips the request. It uses
the two crates the owner approved on 2026-12-04, `rusqlite` (`bundled`) and `ureq`
(`rustls`, `platform-verifier`), as **dev-dependencies** of the existing `orchestra`
crate, so the app library didn't link them yet and no new crate was needed. Both are
normal dependencies now: `rusqlite` since PR 1C and `ureq` since PR 3C-4 (the OpenRouter
HTTPS transport, `crates/orchestra/src/openrouter/https.rs`).

`.github/workflows/rust-builds.yml` builds it with `--locked --release` on a native
runner for each of the six targets, runs it with network access, and writes the program
size to the job summary. The exception is the Apple-chip Mac: GitHub often has none free, so a
pull request builds that target on an Intel Mac without running it, and the push to `main`
after the merge builds and runs it on an Apple-chip one (2026-12-23).

| Target | Runner | Run locally | Run in CI |
|---|---|---|---|
| `x86_64-pc-windows-msvc` | `windows-latest` | built and run, with network | yes |
| `aarch64-pc-windows-msvc` | `windows-11-arm` | no | yes |
| `x86_64-unknown-linux-gnu` | `ubuntu-latest` | no (see below) | yes |
| `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` | no | yes |
| `x86_64-apple-darwin` | `macos-15-intel` | no | yes |
| `aarch64-apple-darwin` | `macos-15` after a merge; on pull requests `macos-15-intel`, build only | no (see below) | after a merge |

Locally, `cargo check --example build_probe` for the Linux and macOS targets whose
standard library is installed stops in the build scripts of `ring` and `libsqlite3-sys`,
because this PC has no C compiler for those targets. Only the libraries (`cargo check
--workspace --lib`) were checked for them. Whether the probe builds and runs on the other
five targets is proved only by the CI jobs, and `windows-11-arm` (which needs a C
compiler for `ring`) is the likeliest to need a fix.

## Quick measurements

These numbers are from Windows on the owner's PC, using Go 1.27.2. The program was built
in this checkout. Each command ran 20 times in an empty temporary folder, which isn't a
Git repository.

| Measurement | Go |
|---|---:|
| Program size, normal build | 19.8 MB |
| Program size, `-trimpath -ldflags "-s -w"` | 13.5 MB |
| `--version` | 26 ms median, 34 ms p90 |
| `status` | 188 ms median, 231 ms p90 |
| `claim` | 41 ms median, 47 ms p90 |
| `emit` | 32 ms median, 46 ms p90 |

**These are only a starting point.** The PC wasn't idle, and the same commands haven't
been run on Linux or macOS. Agree on acceptable limits after the full baseline below.

## Follow-ups (not done in Phase 0)

These are **proposed** as separate changes, so Phase 1 isn't held up. The owner decides.

### Sample data made with Go (about 1–2 days, needed before PR 1C)

A Go test-only generator will create safe, made-up data with the real Go code, in a
temporary folder:

- **Projects and sessions:** all statuses, including an `interrupted` turn,
  `cleanup_failed`, an idle session with pending cleanup, and merged and discarded
  sessions.
- **Events and transcripts:** saved events and their transcript copies, including one
  with a missing line.
- **Other saved data:** attachments of each type, a race and a relay run, a worktree,
  agent state for OpenRouter, and settings.
- **Coordination files:** `orchestra.json`, `.orchestra/` locks, `events.jsonl` and
  `daemon_cursor.json`.
- **Recorded agent output:** reuse the 7 files in `internal/players/testdata`.

**It must never use real keys, tokens or private chats.** PR 1C uses this data to
check that Rust can open Go's database.

### Full performance baseline (about 1 day, before the switch)

**Done on Linux and Windows on 2026-12-28; macOS wasn't measured, nor was the time to the
first event of a turn.** Release builds (Go 1.27.5 `-s -w`; Rust musl package) took turns in the same
cloud container (4 processors), with made-up data: one session with 50,000 events, or a Git
project with 200 files, 5 of them changed. Each value comes from 6 to 240 runs per program.
Median / p90, or only the median where it says so:

| | Go | Rust |
|---|---|---|
| Program size | 13.6 MB | 12.1 MB |
| `version` | 3.9 / 4.2 ms | 1.4 / 1.6 ms |
| `status` in a Git project (median) | 10.1 ms | 8.2 ms (43.5 before `runner::Pauses`) |
| Changes of a session (median) | 4.4 ms | 5.1 ms (12.6 before) |
| Server ready, little data | 7.7 / 8.7 ms | 5.1 / 5.8 ms |
| Server ready, 50,000 events | 27.7 / 28.3 ms | 15.2 / 16.1 ms |
| List of sessions | 0.7 / 0.9 ms | 0.7 / 0.9 ms |
| Search in 50,000 events (no match) | 30.5 / 31.3 ms | 19.8 / 20.2 ms |
| Replay: first event | 3.4 / 5.1 ms | 5.6 / 6.1 ms |
| Replay of 50,000 events | 821 / 858 ms | 414 / 422 ms |
| Memory after the start | 13.2 / 13.4 MB | 6.6 / 6.6 MB |
| Highest memory with 50,000 events | 23.2 / 23.4 MB | 9.2 / 9.4 MB |

**On Windows** (three GitHub machines with AMD EPYC processors; Go 1.22 `-s -w`; Rust package;
the same data and numbers of runs). The programs compare the same way on all three. These are
from the middle one, median / p90:

| | Go | Rust |
|---|---|---|
| Program size | 12.2 MB | 10.1 MB |
| `version` | 12.8 / 13.4 ms | 8.4 / 8.8 ms |
| `status` in a Git project (median) | 157 ms | 165 ms |
| Changes of a session (median) | 61 ms | 65 ms |
| Server ready, little data | 17.0 / 18.2 ms | 13.6 / 14.2 ms |
| Server ready, 50,000 events | 47.3 / 48.2 ms | 30.6 / 34.7 ms |
| First start, writing 50,000 events' transcript (one run) | 261 ms | 275 ms |
| List of sessions | 0.7 / 0.9 ms | 0.6 / 0.7 ms |
| Search in 50,000 events (no match) | 38.5 / 40.4 ms | 22.4 / 22.6 ms |
| Replay: first event | 6.2 / 7.9 ms | 4.7 / 4.9 ms |
| Replay of 50,000 events | 2043 / 2085 ms | 573 / 597 ms |
| Memory after the start | 10.8 / 10.9 MB | 8.0 / 8.0 MB |
| Highest memory with 50,000 events | 21.3 / 21.4 MB | 11.3 / 11.3 MB |

Starting git takes most of the time in `status` and the changes there.

The plan was:

Measure these on the same PC and data, on each system: startup until the app is ready,
time to the first event in a fake session, search and replay on a large event log, peak
memory, and program size. Record the median and p90, the settings and the data used.

## PR 1C: database

`crates/orchestra` now has the store's database part: `store.rs` opens a data folder
the way Go's `OpenStore` does (server lock, Go's PRAGMAs and schema on one connection,
recovery of interrupted turns and runs, transcript repair), adds events like `Append`,
and keeps the `cleanup_pending` records (`BeginCleanup`, `EndTurn`, `BlockedSessions`).
`gojson.rs` reads and writes event JSON exactly as Go does: numbers as `float64`, keys
sorted, Go's escapes and Python's spacing. It uses one approved crate, `rusqlite`
(`=0.43.0`, only `bundled`, so SQLite 3.54.1 is compiled in; Go's driver has 3.49.1).

The comparison suite runs a Go and a Rust **database tool** (`tests/parity/dbtool` and
the `db_tool` example) on the same folders, and CI requires `TestDatabaseParity` and all
5 of its parts to pass on each system.

## App server (Phase 3, PR 3A)

`crates/orchestra/src/app.rs` and `app/` hold the core of the local app server (Go's
`internal/app`), on the approved `axum` and `tokio` crates. PR 3A has the checks Go's
`net/http` makes before a handler runs (`app/gohttp.rs`), the loopback, `Origin`,
forwarding and launch-token checks with the security headers and CSP
(`app/security.rs`), routing with Go's 404 and 405 answers (`app/routes.rs`), JSON
bodies (`app/body.rs`), the UI files built in by `build.rs` from `internal/webui/dist`
and the one-use bootstrap nonces (`app/ui.rs`, `app/serve_content.rs`), and the
endpoints that need no sessions, runs or players: `/api/capabilities`, `/api/settings`,
`/api/folders/pick` and `/api/bootstrap`. `app/server.rs` has the 127.0.0.1 listener
and Go's header and idle timeouts; an upgraded WebSocket has no read deadline.
`app/events.rs` and `app/hub.rs` (PR 3B) serve `/api/sessions/<sid>/events`: Go's
handshake answers, journal replay after `?after=`, live records from a bounded queue of
128, and close 1013 for a slow subscriber and at shutdown. `app/data.rs`, `app/turns.rs`,
`app/review.rs` and `app/runs.rs` have the other routes, and `app/manager.rs` the session
manager behind them (turns, isolated sessions, review actions, races and relays). Every
route Go serves is ported. The store stays blocking: handlers call it through `spawn_blocking`, and
no lock is held across `.await`.

The comparison suite runs a Go and a Rust **app tool** (`tests/parity/apptool` and the
`app_tool` example) and sends both the same raw HTTP requests:

```powershell
cargo build -p orchestra --example app_tool --locked
$env:PARITY_CANDIDATE_APP = (Resolve-Path target\debug\examples\app_tool.exe).Path
go test -count=1 -run "TestApp" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_APP
```

## PR 3E: launcher

The Rust program's `serve` and `ui` (also no arguments) run the app server until
Ctrl+C: `crates/orchestra/src/app/launcher.rs` and `src/cli/launch.rs`. Ctrl+C now works on
Linux and macOS as well (`src/interrupt.rs`, tokio's `signal`), so `start` runs there too.
`TestServeCommandMatches` and `TestUICommandMatches` (not on Windows, where it would open
the real browser) run both programs' commands.
