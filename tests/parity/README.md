# Go/Rust comparison suite

This suite runs two finished Orchestra programs and checks that they behave the same.
It tests them from the outside, so the scenarios don't need to change for Rust. The
**reference** is Go. The **candidate** will be Rust.

The approach comes from Anthropic's public posts on
[moving its Messages API to Rust](https://www.anthropic.com/research/migrating-api-to-rust)
and on [large code migrations](https://claude.com/resources/articles/ai-code-migration).
In the first one, the new version passed about 98% of its tests while only about a
quarter of real inputs matched. **Passing copied unit tests doesn't prove that two
programs match.**

## Run it

With no settings, it builds this Go code and compares it with itself:

```powershell
go test -count=1 ./tests/parity
```

To compare two programs, use **full paths**:

```powershell
$env:PARITY_REFERENCE = "D:\builds\orchestra-go.exe"
$env:PARITY_CANDIDATE = "D:\builds\orchestra-rs.exe"
go test -count=1 ./tests/parity
Remove-Item Env:PARITY_REFERENCE, Env:PARITY_CANDIDATE
```

Reports group differences by a short **fingerprint**: the part that differs, where the
first difference is, and the change in length. Differences in one group probably have
the same cause. Reports leave out the text. To include it, set `PARITY_SHOW_TEXT=1`,
which is safe here because every scenario uses made-up data.

## Lock tests

`locks_test.go` checks that two programs can't hold the same OS lock at once. It uses
small test-only **lock holders**, not the full programs:

- **Go:** `lockholder/`, using Go's real `bus` and `app` code.
- **Rust:** `crates/orchestra-platform/examples/lock_holder.rs`.

Each holder takes the guard lock (`guard <orchestra-folder>`) or the server lock
(`server <data-folder>`), prints `locked` (or `owned`), and holds it until its stdin
closes. With no settings, the Go holder is compared with itself. To compare Go with
Rust, build the Rust holder, then give its **full path**:

```powershell
cargo build --locked -p orchestra-platform --example lock_holder
$env:PARITY_CANDIDATE_LOCKER = (Resolve-Path target\debug\examples\lock_holder.exe).Path
go test -count=1 -run "Lock|Holds" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_LOCKER
```

The tests run in both directions. They check that a second holder waits, or sees the
server lock as owned, that a lock is free again after its holder crashes, and that both
leave the same `server.lock` contents. `TestLockTestsCatchBrokenHolders` makes sure they
catch 3 broken Go holders.

## Process tests

`procs_test.go` checks that two programs find, start and stop programs the same way.
Like the lock tests, it uses small test-only **process tools**:

- **Go:** `proctool/`, using Go's real `runner` code. It also has the helper modes
  that make the process tree, so both tools stop the same tree.
- **Rust:** `crates/orchestra-platform/examples/proc_tool.rs`.

`TestProgramSearchMatches` runs the same program searches with set `PATH` and
`PATHEXT` values, including the rules against running a program from the current
folder. `TestShimGuardMatches` compares the guard that refuses `cmd.exe` syntax in
arguments to `.cmd` and `.bat` files, message included. `TestStoppingEndsTheWholeTree`
starts a child that starts a grandchild, stops the group while the child runs and after
it exits, and checks that the grandchild never writes its marker file. A control run
first shows that the grandchild does write it when nothing stops it.

```powershell
cargo build --locked -p orchestra-platform --example proc_tool
$env:PARITY_CANDIDATE_PROCS = (Resolve-Path target/debug/examples/proc_tool.exe).Path
go test -count=1 -run "TestProgramSearchMatches|TestShimGuardMatches|TestStoppingEndsTheWholeTree" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_PROCS
```

On Windows, `shimargs_test.go` also checks what a `.cmd` file receives.
`TestShimReceivesTheSameArguments` compares the raw `%*` and `%1`–`%9` in 28 cases.
Rust's standard library quotes some arguments differently from Go; those cases carry
the measured Rust value as an approved difference (see `docs/rust/PORTING.md`), so any
new difference fails. `TestNodeBehindAShimGetsTheArgumentsSent` then checks what
matters for agent CLIs: Node behind an npm-style shim receives exactly the arguments
sent, from both programs. It needs Node on PATH.

`TestProcTestsCatchBrokenTools` makes sure they catch 3 broken Go tools on each system.
On Windows, closing the Job Object stops whatever is left in it, so a stop that is only
claimed looks right from outside. That mistake is used on Linux and macOS, and Windows
uses a job that lets processes leave it instead.

## Database tests

`db_test.go` checks that a candidate opens Go's SQLite data folder the way Go does. It
uses small test-only **database tools**:

- **Go:** `dbtool/`, using Go's real `app` store code (`OpenStore`, `Append`,
  `BlockedSessions`, `BeginCleanup`, `EndTurn`).
- **Rust:** `crates/orchestra/examples/db_tool.rs`, using the Rust store
  (`crates/orchestra/src/store.rs`). Build it with
  `cargo build --locked -p orchestra --example db_tool`.

The Go tool always makes the sample data (`make`: two projects, sessions in several
statuses, non-ASCII and escaped JSON payloads, a running turn and race left by a crash,
and cleanup_pending records) and reads the result (`dump`). The candidate only has to
implement these commands, with the same output and exit codes. Every `<dir>` is a full
path; an empty or relative one exits with 2.

| Command | Does | Prints |
|---|---|---|
| `add-event <dir> <session-id> <json-object>` | open (lock + recovery), `Append` the event, close | `added <seq>` |
| `blocked <dir>` | open, list `BlockedSessions` | `blocked <session-id> <status> <project-id>` per line, sorted by session id, or `none` |
| `begin-cleanup <dir> <session-id>` | open, `BeginCleanup` | `ok` |
| `end-turn <dir> <session-id> <status> clean\|unclean` | open, `EndTurn` | `ok` |
| `hold <dir>` | open, wait until stdin closes, close | `locked` |

If another program holds the data folder, each command prints `owned` and exits with 3
without changing anything. An unknown session exits with 1 (`error: Unknown session` on
stderr); an event that isn't a JSON object, or wrong arguments, exit with 2. The test
payloads use only whole numbers, because Go reads JSON numbers as `float64`.

`TestDatabaseParity` runs the same steps twice on two fresh folders, once with the Go
tool only and once with the candidate for the marked steps, and requires the same step
outputs (ids replaced by names) and the same Go dump:

- **candidate adds events Go reads:** the first add-event must run recovery before it
  adds the event (`added 3` to the interrupted turn); then events with non-ASCII text,
  escapes, JSON inside a string, and the types that change a session's status,
  backend id or cleanup record. The last one checks that the transcript mirror is written.
- **candidate sees Go blocks:** including a merged session blocked only by its record.
- **candidate blocks Go:** records the candidate adds or removes are what Go then sees.
- **Go holds, candidate refuses** and the reverse: never open in both at once.

The dump leaves out only values that must differ between two folders, each checked
first: random ids (sessions are named by title, projects by name), saved times (each
must be plain seconds within a day of now; event times must not go back within a session
and `updated` must not be before `created`), and folder paths (shown under `<dir>`).
Lists the app returns in time order are sorted by name, because two saves can share a
time. The dump also reads the raw `cleanup_pending` table, the schema, and SQLite's
`integrity_check` and `foreign_key_check`, and compares each transcript, as found before
opening, with the journal.

```powershell
$env:PARITY_CANDIDATE_DB = "D:\builds\db_tool.exe"
go test -count=1 -run "TestDatabaseParity" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_DB
```

`TestDatabaseTestsCatchBrokenTools` makes sure the tests catch 6 broken Go tools: one
that drops non-ASCII text, one that ignores cleanup_pending, one whose new turn writes
no record, one that skips recovery, one without the server lock, and one that doesn't
write the transcript mirror.

## What it checks

- **Each scenario:** exit codes, output and every file, except inside `.git`. It checks
  after every command, not just at the end.
- **Both programs in one folder:** they take turns, and each one gets to go first.
- **Competing programs:** only one can get the writer lock, events written at the same
  time aren't lost, and both programs wait for the OS-level lock.
- **The suite itself:** it must catch every deliberately broken Go build in
  `judge_test.go`.

## Rules

1. **Don't guess.** If you're not sure what Go does, add a scenario and find out.
2. **Copy what Go does, including its quirks.** If it's a bug, fix it in Go separately.
3. **There's no list of allowed differences.** The owner must approve any exception.
   Some Go error messages may need one, such as those from its JSON parser.
4. **Only hide values that must change, and check them first.** See `normalize.go`.
   Never hide something just to make a test pass.
5. **Never weaken or remove a scenario to make the candidate pass.**
6. **When you find a new kind of mistake, add a broken build for it.** If the suite
   misses it, add a scenario that catches it.
7. **Review the code too.** Matching results don't prove that it's good code. It could
   be copying the expected answers.

## Safety

The suite uses only temporary folders, with a separate home folder and no personal Git
settings. It runs only `init`, `status`, `claim`, `release` and `emit`, and refuses
everything else. **Don't add a command that can reach the real keyring, agents, app
data or a Git remote** until it has its own isolated setup.

## Not covered yet

| Area | Needed before |
|---|---|
| `listen`, `run`, and `start` with its handoff pipeline (using a local bare remote) | Rust Phase 2 is finished |
| Stopping processes, including failed cleanup | Rust PR 1B is finished |
| Runs, settings and player states written by the candidate (Go writes them and the dump reads them) | Rust Phase 5 is finished |
| Saved keys, using a test-only service name | Rust PR 1D is finished |
| Agents and chat, using recorded output | Rust Phase 3 is finished |
| Tools and OpenRouter, using a local fake server | Rust Phase 4 is finished |
| HTTP, WebSocket and the browser tests | Rust Phase 5 is finished |
| Crashes while a file or the database is being saved | Each phase that saves data |
| Other command-line details, such as `--help` for the whole program | Rust Phase 2 is finished |

A pass only means that the programs matched **in these scenarios**. Before the switch,
they must also be compared on copies of real data, followed by the two-week trial.
