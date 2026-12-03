# Rust migration: Phase 0

The backend is moving from Go to Rust. Go stays the shipping program until the owner
approves the switch. The full plan is kept outside the repository, as the owner asked.
`CHECKPOINT.md` records its decisions and the current step, and
`.claude/rules/agent-orchestra.md` has the rules for Rust code.

## Go reference

Rust is compared with **`main` at `4a3bdd7`**. It includes the agent cleanup fix (#19),
the comparison suite (#20) and the Verify cleanup fix (#21). If a later Go fix changes
the reference, record it in `CHECKPOINT.md`.

## Test checklist

[GO-TESTS.md](GO-TESTS.md) lists every Go test that Rust must match: **378 tests in 19
packages**. That count has 370 tests from `4a3bdd7`, plus 8 new tests for `model`, which
had none. It also lists **40 table cases** run with `t.Run`.

- **Before Rust code:** fill in the **Rust test** column for that code's Go tests.
- **Platform-specific tests:** 6 only run on Linux or macOS, and CI runs them there. 3
  were skipped on Windows: the two symlink tests need a permission Windows doesn't give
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
library with no new crates and no `unsafe` code. [PORTING.md](PORTING.md) lists the one
approved differences. CI runs the
Rust checks on Windows, Linux and macOS, compares the Go and Rust lock holders on each
system, and fails if any of the 4 lock tests didn't run.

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

Measure these on the same PC and data, on each system: startup until the app is ready,
time to the first event in a fake session, search and replay on a large event log, peak
memory, and program size. Record the median and p90, the settings and the data used.
