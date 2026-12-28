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
$env:PARITY_CANDIDATE = "D:\builds\orchestra.exe"
go test -count=1 ./tests/parity
Remove-Item Env:PARITY_REFERENCE, Env:PARITY_CANDIDATE
```

To compare every Rust program with Go at once, as CI's parity job does, run
`.github/scripts/parity.sh Windows` (or `Linux`) from Git Bash. It builds the Rust
programs and the Go reference, sets every candidate variable, runs the suite and then
checks the result with `.github/scripts/parity-check.sh`: each test must pass, except a
fixed list that must skip on that OS (the checks that build broken copies of Go, and the
key tests, which run in their own CI step). A missing variable makes the suite compare
Go with itself without failing, so a check that should have skipped and passed instead
fails the job. Set `PARITY_OUT` to keep the log outside the checkout.

Reports group differences by a short **fingerprint**: the part that differs, where the
first difference is, and the change in length. Differences in one group probably have
the same cause. Reports leave out the text. To include it, set `PARITY_SHOW_TEXT=1`,
which is safe here because every scenario uses made-up data.

## Lock tests

`locks_test.go` checks that two programs can't hold the same OS lock at once. It uses
small test-only **lock holders**, not the full programs:

- **Go:** `lockholder/`, using Go's real `bus` and `app` code.
- **Rust:** `crates/orchestra-platform/examples/lock_holder.rs`.

Each holder takes the guard lock (`guard <orchestra-folder>`), the server lock
(`server <data-folder>`) or the daemon lock (`daemon <orchestra-folder>`), prints
`locked` (or `owned`, or `running`), and holds it until its stdin closes. With no settings, the Go holder is compared with itself. To compare Go with
Rust, build the Rust holder, then give its **full path**:

```powershell
cargo build --locked -p orchestra-platform --example lock_holder
$env:PARITY_CANDIDATE_LOCKER = (Resolve-Path target\debug\examples\lock_holder.exe).Path
go test -count=1 -run "Lock|Holds" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_LOCKER
```

The tests run in both directions. They check that a second holder waits, or sees the
server or daemon lock as held, that a lock is free again after its holder crashes, and
that both leave the same `server.lock` contents. `TestLockTestsCatchBrokenHolders` makes
sure they catch 4 broken Go holders (one takes the daemon lock as shared, which only two
copies of the same holder reveal).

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

## Player tests

`players_test.go` checks that two programs run the agent CLI players (Claude Code,
Codex exec, the Codex app server and Antigravity) the same way, with small test-only
**player tools**:

- **Go:** `playertool/`, using Go's real `players` and `registry` code. Copies of it
  named `claude`, `codex` and `agy` play the agent CLIs, and the Go build is always the
  fake, so both tools talk to the same fakes. No real agent CLI runs: `PATH` holds only
  the fakes.
- **Rust:** `crates/orchestra/examples/player_tool.rs`.

`TestPlayersMapRecordings` feeds every recording in `internal/players/testdata` to
every mapper, ending with exit codes 0, 1 and -1, and compares the events.
`TestPlayersTurns` runs whole turns: the events, the command line and stdin each CLI
received, every message the scripted app server received (permission answers
included), cancel, failed and refused turns, a CLI that is not installed, and the
option errors. The random part of approval ids is replaced before comparing.
`TestPlayersDisplayCommandMatches` compares how Codex command lines are shown (Go's
regular expressions against the Rust parser) on about 30000 generated lines: quotes,
spaces, `.exe`, `-NoProfile`, upper case, doubled and nested quotes, trailing newlines.

```powershell
cargo build --locked -p orchestra --example player_tool
$env:PARITY_CANDIDATE_PLAYERS = (Resolve-Path target\debug\examples\player_tool.exe).Path
go test -count=1 -run "TestPlayers" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_PLAYERS
```

## Key tests

`keys_test.go` checks that a key saved by one program is read by the other, using the
**real OS keyring**: the Windows Credential Manager, the macOS login keychain, or the
Secret Service on Linux. Because they write to the keyring, they only run when
`PARITY_KEYS=1` is set; an ordinary `go test ./...` skips them. They use only the
test service name `agent-orchestra-parity-test` and made-up keys
(`sk-or-v1-FAKE-parity-...`), never the app's own `agent-orchestra` entry, and delete
their entries when they end, even after a failure. On Linux they are skipped when no
Secret Service is reachable (for example with no D-Bus session or `gnome-keyring`).

Like the other tests, they use small test-only **key tools**:

- **Go:** `keytool/`, using Go's real `openrouter.GetKeyAt` and `SetKeyAt`. These two
  exist only in builds with the `paritytest` tag, which the suite passes
  (`go build -tags paritytest`); the released program can't reach another entry.
- **Rust:** `crates/orchestra-platform/examples/key_tool.rs`, using
  `orchestra_platform::keys`. The functions it needs exist only with the crate's
  `parity-tools` feature (off by default). Build it with
  `cargo build -p orchestra-platform --features parity-tools --example key_tool`.

Each tool takes `save|read|delete <service> [<account>]`, with `openrouter` as the
default account. The names are checked against an **allowlist** before any keyring
call: the service must be exactly `agent-orchestra-parity-test` and the account exactly
`openrouter` or `parity-other`. Anything else exits with 2, including the app's own
`agent-orchestra`, case variants (Windows target names ignore case), names with extra
spaces or dots, other non-ASCII spellings and `openrouter@agent-orchestra`. `save` saves
stdin exactly as given and prints `ok`. `read` prints `found <bytes> <sha256>` (the
key's length in UTF-8 bytes and the first 12 hex digits of its SHA-256) or `none`;
it never prints the key. `delete` removes what `read` could find (on Windows, the
targets `<service>` and `<account>@<service>`) and prints `ok`, also when there was
nothing to remove. A refused key or keyring failure prints `error: <message>` and
exits with 1.

`TestKeyToolsRefuseOtherNames` always runs, without the keyring: both tools must
refuse a list of such names with exit 2. It only runs `save` with a key the app
refuses (it has a space), so even a tool without the allowlist stops at the key check
and never reaches the keyring. `TestNameCheckCatchesBrokenTool` checks that it catches
a Go tool without the allowlist.

`TestSavedKeysMatch` saves, reads, replaces and deletes a key in both directions.
`TestBadKeysAreRefused` compares the message for keys with whitespace.
`TestFallbackTargetMatches` (Windows) reads a key from `openrouter@<service>` when the
service target belongs to another user name, and checks that saving over it keeps the
other user's key. `TestKeyTestsCatchBrokenTools` makes sure they catch broken Go tools
(on Windows: a key read as UTF-8 instead of UTF-16LE, and a fallback target that is
not read).

The key tests use fixed entry names, so **two key test runs at the same time under one
login collide** (for example two checkouts, or CI and a local run on one machine). Run
them one at a time. A run that is killed before its cleanup leaves its test entries
(`agent-orchestra-parity-test`, and on Windows `openrouter@agent-orchestra-parity-test`
and `parity-other@agent-orchestra-parity-test`) until the next run deletes them when
it starts. They hold only made-up keys; `cmdkey /list | findstr parity` shows them on
Windows.

```powershell
$env:PARITY_KEYS = "1"
$env:PARITY_CANDIDATE_KEYS = "D:\builds\key_tool.exe"   # the Rust tool; leave out to compare Go with itself
go test -count=1 -run "Key|Fallback" ./tests/parity
Remove-Item Env:PARITY_KEYS, Env:PARITY_CANDIDATE_KEYS
```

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

## App server

`TestAppServerMatches` starts the Go app tool (`tests/parity/apptool`) and the
candidate named by `PARITY_CANDIDATE_APP` (the Rust `app_tool` example; a full path),
each on its own data folder and random port, with the same made-up launch token on
stdin. It sends both the same raw HTTP requests, over about 150 scenarios in "api" and
"ui" mode: token, Host, Origin and forwarding checks, every route's 404 and 405,
escapes, `Expect`, `OPTIONS *`, WebSocket upgrades, settings, the folder picker, the
UI shell and assets with `Range` and `If-*` headers, and the bootstrap exchange. It
compares the status line, headers (the port and `Date` are hidden), framing, body and
whether the connection closed. `TestAppServerStopsSlowHeaders` checks that both cut off
an unfinished request head after about 10 seconds without a reply, and
`TestAppServerListensOnlyOnIPv4Loopback` that both listen on 127.0.0.1 only. Without
`PARITY_CANDIDATE_APP`, Go is compared with itself.

The `TestAppEvents*` tests (`appws_test.go`) cover the session event stream over
WebSocket. Both tools start on a copy of one data folder made by the Go `dbtool`, and
take stdin commands after the token (`publish <sid> <json>`, `flood <sid> <n> <bytes>`
and `journal <sid>`, each answered with one line). They compare the handshake answers (bad `after`, unknown
session, methods, versions, keys, subprotocols, and the `101` headers), replayed and
live frames (also across replay pages), answers to client frames (ping, pong, text,
binary, fragments, the 32768-byte read limit, closes), a stream that stays open past
the 10 s header timeout, the 1013 close at shutdown, a slow subscriber closed with
1013 that can replay the rest, and a client that sends pings without reading the pongs
(the server must stop reading, then drop the connection without a close frame). `TestAppEventsClientProtocolErrorsMatch` sends frames
that break RFC 6455; the Rust answers that differ are listed in `pendingProtocolErrors`
(see `docs/rust/PORTING.md`) and must match exactly. `PARITY_SHOW_TEXT=1` logs each
answer.

`TestAppDataMatches` (`app_data_test.go`, PR 3C-1) covers players, projects, sessions
(created without a turn), search and attachments. Both tools serve a copy of one
`dbtool make` folder with the same attachment files and file times planted in it (and,
on Windows, a junction named like an attachment). It sends about 120 requests in
order, errors included: unknown or non-UTF-8 project and session ids, bad JSON,
missing and extra fields, unknown players, odd and over-long search queries, and
attachment names with `..`, `%2F`, `%5C`, drive letters, UNC paths, NUL bytes and
streams, plus `Range` and `If-*` date headers. The subtest `git project` adds a git
project on each tool and compares a session made there (which gets `base_commit`); its
git ignores the user's and the system's settings. Without git on `PATH` the subtest is
skipped by name, or fails when `CI` is set. The tools both answer `/api/players` from
the same fixed player list. Only two things are normalised, in this test only: a
32-hex-digit id not in the seed becomes `{new-N}` (numbered by first appearance in that
tool's answers), and a time between the test's start and a minute from now becomes
`{now}`: `created` only in an object the seed didn't make, `updated` and `last_opened`
in any (opening the folder rewrites the seed's interrupted and unconfirmed sessions,
and adding a seeded project again its `last_opened`). Every seeded time the servers
didn't write is older than the test, so it is compared exactly. When either changes a
body, its `Content-Length` must first equal the raw body's length, then becomes
`{length}`. A few reference answers are also checked
(for example `201` for a new session and `404` for a junction), so the cases test what
they say.

`TestAppTurnsMatch` (`app_turns_test.go`, PR 3C-4) covers the turn routes: send a
message, cancel a turn and answer a permission request. Both tools run in "agents"
mode (`apptool <data> api agents`), so every session gets the same made-up agent,
which answers a prompt by its first word: `echo <text>`, `ask` (asks for `req-1` and
waits for the answer), `wait` (until cancelled), `fail` and `silent`. It starts no
programs. Each tool gets its own project folder (a turn holds the folder's writer
lock), written as `{folder}`. The test sends bad message, cancel and permission
bodies, then runs turns one at a time: after each, it waits until no session is
running and compares the session list. At the end it compares each session's journal,
read with the stdin command `journal <sid>` (the stored events, tab-separated). Ids
and times are normalised as in `TestAppDataMatches`, and journal `timestamp`s become
`{ts}`. The seq numbers must count 1, 2, 3, ...; then each `permission.answered` is
moved to just after its `permission.requested`, because it is journalled after the
agent gets the answer, so the agent's next events can come first in Go too.
`TestTurnTestsCatchBrokenTools` makes sure the test catches 6 broken Go tools: a `200`
for a message, no title from the prompt, a second turn in a busy session, an answer
that isn't journalled, a cancelled turn that ends idle, and a failure without its
reason.

`TestAppReviewMatches` (`app_review_test.go`, PR 3D-2) covers the review route of
isolated sessions: the review state, commit, discard, merge, pull request and verify,
with bad bodies, unknown and plain sessions, uncommitted work, a conflict, a nested
repository, a worktree on another branch, with a changed `.git` link or deleted, and
requests sent while Verify or a turn runs. Each tool gets its own git project, made
with the same commit dates. Nothing outside the test's folders is reached: the remote
is a bare repository there, and a made-up `gh` that only prints its arguments comes
first on `PATH`. The user's and the system's git settings are ignored. At the end it
compares the sessions' journals, the project's files, branches and merge message, and
what was pushed. Besides ids and times it hides each server's own folders (`{folder}`,
`{data}`, `{remote}`), worktree names (`{id}`), the hashes of commits the servers made
(`{commit}`, `{merged}`) and Verify's duration (`{seconds}`). Without git it is skipped
by name, or fails when `CI` is set. `TestReviewTestsCatchBrokenTools` makes sure it
catches 9 broken Go tools, such as a merge over uncommitted work, a failed merge that
isn't aborted, and Verify reading the worktree's own command.

`TestAppRunsMatch` (`app_runs_test.go`, PR 3D-3) covers races and relays: every refused
request, relays with several rounds, fallbacks, failures, agent settings in the folder
and very long tasks, diffs and reviews, and races that are kept, refused, cancelled and
cut short by a shutdown. An agent's model is its script (see `scriptedPlayer` in
`apptool`). After each run it compares the run and the journals of its sessions, which
hold the prompts the relay wrote, and at the end the project's files, branches and
`.orchestra/events.jsonl` and the stored rows of the `runs` table.
`TestRunTestsCatchBrokenTools` makes sure it catches 15 broken Go tools, such as a
missing verdict that approves, a reviewer that waits for the user, entrants that run one
after another, and a fallback started beside agent settings.

```powershell
cargo build -p orchestra --example app_tool --locked
$env:PARITY_CANDIDATE_APP = (Resolve-Path target\debug\examples\app_tool.exe).Path
go test -count=1 -run "TestApp" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_APP
```

## Model tools

`tools_test.go` compares the file and shell tools that API models use. The Go tool
(`tests/parity/tooltool`) is the reference, or `PARITY_REFERENCE_TOOLS`; the candidate
is `PARITY_CANDIDATE_TOOLS` (the Rust `tool_tool` example; a full path). Without them,
Go is compared with itself.

- `TestFileToolsMatch` builds two identical workspaces (a project with `.git`,
  `.orchestra`, a hard link to `.git/config`, junctions on Windows or symlinks
  elsewhere, and a folder outside the project), runs about 90 calls in each (reads,
  line ranges, listings, glob, grep, writes, edits, and escapes through `..`, absolute,
  drive-relative, UNC, device and stream paths, links and junctions), and compares the
  answers (with the workspace written as `<base>`) and every file left on disk, inside
  and outside the project.
- `TestShellToolMatches` runs the same commands with both: output caps, exit codes,
  UTF-8 split across reads, hidden secret variables, timeouts and their text, bad
  timeouts, and a grandchild that keeps the output open, stopped by a timeout and by a
  cancel. Commands run the Go tool's helper modes. After both runs, no grandchild may
  have written its marker.
- `TestToolPolicyAndSchemasMatch` compares the permission policy and the schemas.
- `TestToolTestsCatchBrokenTools` builds six broken Go tools (no confinement after
  resolving, metadata writes allowed, hard links writable, no output cap, secrets
  passed on, commands outside their job or process group) and checks that the tests
  above notice each one. It skips when either variable is set, and with `-short`.

```powershell
cargo build -p orchestra --example tool_tool --locked
$env:PARITY_CANDIDATE_TOOLS = (Resolve-Path target\debug\examples\tool_tool.exe).Path
go test -count=1 -run "Tool" ./tests/parity
Remove-Item Env:PARITY_CANDIDATE_TOOLS
```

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

`doctor` and `models` have such a setup, on Linux only (`agents_test.go`): `PATH` holds only
made-up agents, D-Bus (the keyring) points at a socket that doesn't exist, and
openrouter.ai is a server in the test, behind a proxy that connects to nothing else.
`models` without a connection is also compared on Windows: it reads no key, and the proxy
it is told to use doesn't exist.
`shortcut` runs on every system (`shortcut_test.go`): the home folder, the Start menu folder
and the XDG folder are all temporary. `openrouter-key` runs on a terminal of its own on Linux
(`keyprompt_linux_test.go`), with the keyring shut out, so nothing is ever saved.
`chat` runs on every system (`chat_test.go`) with `PATH` holding only the made-up agents of
`playertool`, and on a terminal of its own on Linux (`chat_linux_test.go`). OpenRouter is
never asked for: it would read the real key on Windows and macOS.
`stop_linux_test.go` ends `chat`, `serve` and `start` with every signal while a made-up agent
or a Verify command hangs, and looks whether that is gone.

## Not covered yet

| Area | Needed before |
|---|---|
| `listen`, `run`, and `start` with its handoff pipeline (using a local bare remote) | Rust Phase 2 is finished |
| Stopping processes, including failed cleanup | Rust PR 1B is finished |
| Runs, settings and player states written by the candidate (Go writes them and the dump reads them) | Rust Phase 5 is finished |
| Saved keys from the full programs (the key tools cover the keyring) | Rust PR 1D is finished |
| Tools and OpenRouter, using a local fake server | Rust Phase 4 is finished |
| HTTP, WebSocket and the browser tests | Rust Phase 5 is finished |
| Crashes while a file or the database is being saved | Each phase that saves data |
| Other command-line details, such as `--help` for the whole program | Rust Phase 2 is finished |

A pass only means that the programs matched **in these scenarios**. Before the switch,
they must also be compared on copies of real data, followed by the two-week trial.

## Comparing on a copy of your real data

`realdata` compares both programs on a copy of the data folder. Run it yourself, on the
computer with the data. Close Orchestra first, then in PowerShell, in this repository:

```powershell
go build -o orchestra-go.exe ./cmd/orchestra
cargo build --release --locked -p orchestra
$rust = Join-Path (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory "release\orchestra.exe"
go run ./tests/parity/realdata -go orchestra-go.exe -rust $rust
```

It uses the default data folder, `.orchestra` in your user folder. For data that you opened with
`--data-dir`, add `-data <that folder>`.

- **Your data is only read.** The tool copies the database, transcripts and attachments to a
  private temporary folder and deletes that at the end. If it is ended by force, delete
  `orchestra-realdata-*` in the temporary folder yourself. It needs free space for several
  times the size of your data. It refuses data that holds links.
- **Your projects aren't touched.** It doesn't ask for changes or reviews, which run git there,
  and starts no agent. Nothing is sent over the internet.
- **What it prints can be shared.** It names items by number, such as "event 45 of session 3",
  with sizes and the known kinds of events, but no text, names or paths from the data.
- **What it compares:** projects, sessions, events, races and relays, search with up to 20
  words from the data, attachments, and everything each program saves: the database with its
  tables and settings, transcripts and attachments. Then each program continues on the copy the
  other one used, as after a switch, or after going back.
- **What it leaves out:** agents and their sign-in, changes and reviews, saved keys (it doesn't
  ask for the settings page, which looks whether there is a key), and worktrees.

The last line says "No differences." or how many there are.

## Launch commands

`launch_test.go` runs the real `serve` and `ui` commands of both programs with temporary
home and data folders. `TestServeCommandMatches` compares the output, a few answers, a second
server on the same data folder (each program refusing the other's) and Ctrl+C.
`TestUICommandMatches` puts a fake browser on `PATH` and compares the address it is given,
that its code works exactly once, the text shown when there is no browser, and the default
data folder. It skips on Windows, where the real browser would open; Ctrl+C is compared
only on Linux and macOS.
