# Local server and durable sessions (Phase 3)

Phase 3 supplies the backend used by the Phase 4 [window](WINDOW.md). It serves
HTTP and WebSocket APIs, runs one process on your machine, and stores local
conversation history, and uses the existing players and writer-lock engine.

## Start

Start the API only (no workspace UI):

```powershell
orchestra serve
```

`serve` reserves a random port on **127.0.0.1** and prints its URL and a new launch
token to your terminal. Keep the token private. It authorizes project access and
agent execution; it is never saved to disk or included in request URLs. Access logs
are disabled. Ctrl+C shuts down live turns and the server. `--data-dir <folder>`
selects a separate private data directory, useful for testing.

The app extra does not include OpenRouter credentials. Install `[app,openrouter]`
and use the hidden `openrouter-key` prompt separately when you choose to configure
that backend. Phase 2 live provider acceptance remains pending; no key setup or paid
model call was performed for this phase.

## HTTP

With API-only `serve`, every route requires `Authorization: Bearer <launch-token>`.
The UI launcher additionally serves an inert public `/` and `/assets/*`, plus
`POST /api/bootstrap` for its exact-Origin, one-use nonce exchange. Project/session
APIs stay authenticated in both modes. See [the bootstrap contract](PHASE4-BOOTSTRAP.md).
Use exactly the printed
`http://127.0.0.1:<port>` authority. `localhost`, other hosts/ports, foreign or `null`
Origins, duplicate authorization/authority headers and forwarded-authority headers
are rejected. An omitted Origin is allowed for native clients with the token.
Browser requests must use the exact local HTTP Origin. There is no permissive CORS.

JSON requests require `Content-Type: application/json` and are limited to 1 MiB.
Explicit validation, missing resource and conflicting turn/recovery errors return JSON with
400, 404 and 409 respectively; oversized bodies return 413. Successful message
submission returns 202 immediately; the turn belongs to the session manager.
Unexpected implementation exceptions remain server errors instead of being
misclassified as client mistakes.

| Method | Path | Body/result |
|---|---|---|
| GET | `/api/players` | Local player health and tools-capable OpenRouter catalog; no paid request |
| GET | `/api/players/{id}/options` | What the agent offers: `{"models":[{"id","name","about","default","more","efforts","default_effort","needs_effort"}],"error"}` (below) |
| GET | `/api/capabilities` | Whether an authenticated native folder picker is available |
| POST | `/api/folders/pick` | Empty object; native folder path or null, or an error in browser-only mode |
| GET/POST | `/api/projects` | List projects / add `{"path":"D:/my-project"}` |
| GET/POST | `/api/projects/{pid}/sessions` | List / create with `player`, optional `model`, `effort`, `title`, `permission`, `isolated` (`true`: own git worktree and branch) |
| DELETE | `/api/projects/{pid}` | Take a project out of the list; its folder and its sessions stay (below) |
| PATCH | `/api/sessions/{sid}` | Any of `model`, `effort` (string or null), `permission`, `title`, `archived` (true or false); the session (below) |
| DELETE | `/api/sessions/{sid}` | Delete a session for good (below) |
| POST | `/api/sessions/{sid}/messages` | `{"prompt":"Explain the parser"}` |
| POST | `/api/sessions/{sid}/cancel` | Cancel current turn; optional recovery confirmation described below |
| POST | `/api/sessions/{sid}/permissions/{rid}` | `{"allow":true}` or `false` |
| GET | `/api/sessions/{sid}/diff` | Saved Git base, tracked diff, untracked filenames and truncation flag |
| GET | `/api/sessions/{sid}/review` | What review can do now: `isolated`, `status`, `branch`, `target_branch`, `ahead`, `dirty`, `has_remote`, `gh_available`, `verify_command`, `problem` |
| POST | `/api/sessions/{sid}/review` | `{"action":"commit","message":"..."}`, `{"action":"merge"}`, `{"action":"pr","title":"...","body":"...","confirm":"..."}` (all optional; `confirm` below), `{"action":"discard","confirm":true}`, `{"action":"verify"}` (202) |
| GET/POST | `/api/projects/{pid}/runs` | List runs / start a race or relay (below) |
| GET | `/api/runs/{id}` | One run: `kind`, `status`, `state` (prompt, members, rounds, verify, winner, notes, error) |
| POST | `/api/runs/{id}/cancel` | Stop a running run; its current turns are cancelled |
| POST | `/api/runs/{id}/keep` | `{"session_id":"..."}`: keep one finished race entry (commit + merge it, discard the rest) |
| GET/PUT | `/api/settings` | `default_player`, `permission`; response also includes `openrouter_key_present` |

Settings never accept or return API keys. Health/key-presence checks do not establish
credit balance or access to a particular paid model. There is no default OpenRouter
model; select one explicitly when creating its session.

Git inspection disables external diffs, text conversion and repository filesystem
monitor commands. It never stages, commits, pushes or invokes a verification/ship
pipeline. Tracked diff output is capped at 1 MiB; untracked files are listed, not
loaded into the diff. A project without a Git base returns an empty diff with a null
base. Plain sessions use the project folder.

## Models, effort and access of a session

**What an agent offers.** The agent's own program is asked, which takes 1 to 15 seconds. The
answer is kept for ten minutes; `?fresh=1` asks again, and requests at the same time start one
program. If there is no list (not installed, not signed in, no answer), `models` is empty and
`error` says why; an error isn't kept. OpenRouter's list is public and needs no key.

- Only asking runs nothing of yours: the program works in an empty folder in the data folder
  (`ask/<agent>`), and hooks, MCP servers and plugins are off. Claude Code gets `--safe-mode`,
  no settings files and no tools (what an administrator has set still holds); Codex starts no
  thread and has its plugins off; Antigravity has no such switch and gets a home folder of its
  own (`ask/antigravity-home`). After 15 seconds, or when Orchestra closes, the program and
  everything it started are stopped.
- Because its settings files are left out, Claude Code can't see a key that is only named there,
  and says that nobody is signed in. On Linux and macOS the same can happen to an Antigravity
  that keeps its sign-in in a file. Type the model then.

**Effort** is how much the agent thinks. `null` leaves it to the agent. Claude Code and
Antigravity know `low`, `medium`, `high`, `xhigh` and `max`, Codex also `none`, `minimal` and
`ultra`; not every model has all of them. OpenRouter has none. `needs_effort` says that the agent
lists a model only together with an effort (Antigravity's `gemini-x-high`, offered here as
`gemini-x` with `high`): name one then. Antigravity refuses an effort beside such a full name.

**Changing a session.** Model, effort and access hold from the next turn on, also in a
conversation that goes on. While a turn runs, while the session's race or relay goes on, while
one is being set up in its project, and after a merge or discard they are refused with 409; a
new title never is. A model that no list has is allowed. The journal gets an event
`session.changed` with only the keys that changed. Codex and Claude Code keep the last model of
a conversation when none is named, so after going back to `null` Orchestra names the agent's own
one: for Claude Code the account's default, for Codex the model of its settings, else its
default. Antigravity can't be told, nor can Codex with `ORCHESTRA_CODEX_TRANSPORT=exec`; they
may keep the last one.

## Archiving, deleting, removing

- **Archive** (`{"archived":true}`): nothing is deleted. The list of sessions has archived ones
  too, with `archived`, so that a page can show them apart. A new message takes a session out of
  the archive, as `{"archived":false}` does.
- **Delete** (`DELETE /api/sessions/{sid}`): the conversation with its transcript and pictures is
  gone for good. Files of the project are not touched, and neither is what the agent's own
  program keeps about the conversation. `orchestra.db` doesn't get smaller; the room is used
  again, and until then parts of the text can still be found in the file. Event streams of the
  session are closed. 409 if the session has its own copy of the project that was neither merged
  nor discarded, and if it belongs to a race or a relay, also one that is over: archive it then.
- **Remove a project** (`DELETE /api/projects/{pid}`): only out of the list. Opening the folder
  again (`POST /api/projects`) brings it back with all its sessions, and so does anything that
  begins in it, for example from another window that still shows it.
- All three are refused with 409 while a turn, a review action, a race or a relay goes on there,
  and while a session needs recovery.

## Isolated sessions and review (Phase 5)

- **Where:** an isolated session runs `git worktree add -b orchestra/<id>` from the
  project's HEAD into `<data folder>/worktrees/<project id>/<id>`, never inside the
  project. Parallel isolated sessions are allowed; two turns in one folder are not.
  `.orchestra/` in every folder Orchestra locks contains a `.gitignore` of `*`, so
  lock files never appear in diffs or commits.
- **Actions** (isolated sessions only, never while a turn runs; each holds the
  folders it touches and their writer locks):
  - **commit:** stages everything except `.orchestra/`; refuses a nested git
    repository the agent created.
  - **merge:** `git merge --no-ff` of the session branch into the project's
    checked-out branch. Needs committed session work and a clean project; a
    conflict is aborted and nothing changes. Afterwards the worktree and branch are
    removed and the session is `merged`.
  - **pr:** pushes `refs/heads/orchestra/<id>` from the project folder to the
    project's remote (`git.remote`, default `origin`), then `gh pr create`. If the way
    there is not the one recorded before the first turn of any session in the project,
    the answer is 409 with the reason in `error` and a `confirm` value. The same request
    with exactly that `confirm` goes ahead and records the new way; if anything changed
    in between, the answer is a new question. The way is checked before the push and
    again before `gh` runs. Git refuses to push if the address
    changed in between; the answer is then a new question.
  - **discard:** needs `confirm: true`; removes the worktree, its uncommitted work and
    the branch Orchestra created; the session is `discarded`.
  - **verify** (any session): runs `pipeline.verify_command` from the **project's**
    `orchestra.json` in the session folder, in the background; publishes
    `verify.started` and `verify.result` (`ok`, `exit_code`, last 8 KB of output).
    It runs the session's code (its tests), so treat it like running the agent's work.
  - `merged` and `discarded` sessions refuse new turns.
- **Safety:** agents can write anything in their worktree, so review git commands
  never trust it: hooks are disabled (`core.hooksPath` at the null device, which
  also skips the project's own hooks, including Git LFS `pre-push`), submodule
  recursion is off, worktree commands name the repository with
  `--git-dir/--work-tree`, a changed `.git` link or a worktree switched to another
  branch is refused, and push and `gh` run in the project folder. Worktrees share the
  project's Git settings (`.git/config`), so an agent can change them for the whole
  project. A turn of an isolated session that does ends with a `notice` whose
  `git_settings` names them, never their values. A pull request has to be confirmed
  (**pr** above) if one of these changed: the push or fetch address, the repository where `gh` opens pull requests, or
  a setting that can send a push elsewhere (such as `core.sshCommand`,
  `remote.<name>.receivepack`, `http.proxy` or `credential.helper`). The recorded way is
  in `push-addresses.json` in the data folder. It holds no credentials: a user name and
  password in a web address are left out, and of settings and other hidden parts only a
  hash is kept, so that a change is noticed. An address in an unusual form is not
  repeated in the question, because it could pass for another one; `git remote -v` shows
  it. Events
  `review.committed`, `review.merged`, `review.pr`, `review.discarded` record each
  action in the transcript.

## Runs: race and relay (Phase 6)

A run groups sessions of one project and is driven by the server, not the browser.
Every member works in an isolated session (see above), so nothing reaches the
project until you merge. Agent slots are `{"player": "codex", "model": null,
"effort": null, "fallback": [{"player": "claude", "model": null}]}`; `fallback` (up to 3) is used
when a turn ends with an error whose kind is `quota`.

- **Race:** `{"kind":"race","prompt":"...","entrants":[slot, slot, ...]}` (2 to 4).
  All entrants get the same prompt and run in parallel, each in its own worktree.
  When all have finished, each is verified (if `pipeline.verify_command` is set).
  Status becomes `done`; `keep` merges the chosen entry and discards the others
  (status `kept`).
- **Relay:** `{"kind":"relay","prompt":"...","implementer":slot,"reviewer":slot,
  "max_rounds":3}` (1 to 5). The implementer works in an isolated session. The
  reviewer works in a read-only session on the same worktree; it receives the task
  and the diff and must end with `VERDICT: APPROVE` or `VERDICT: CHANGES`. A missing
  verdict counts as changes. Requested changes become the implementer's next prompt.
  The relay stops on approval or after `max_rounds`, then verifies. The reviewer's
  permission requests are denied automatically; the implementer's wait for you in
  its session. Each round posts `REVIEW_REQUEST` and `REVIEW_VERDICT` to the
  project's `.orchestra/events.jsonl`.
- **Status:** `running`, `done`, `kept` (`keeping` while the merge runs), `failed`
  (see `state.error`), `cancelled`, or `interrupted` (the server stopped while it
  ran). One run at a time per project.
- **Safety:** a second agent never starts in a folder whose changes touch agent
  configuration or instruction files (`.claude/`, `.codex/`, `.gemini/`, `.agents/`,
  `.cursor/`, `.mcp.json`, `CLAUDE.md`, `AGENTS.md`, `GEMINI.md`): the relay stops
  before the reviewer, and a fallback is refused, with the files named. Only the
  reviewer's last line outside code blocks counts as its verdict, and the verdict
  only ends the relay; it never merges anything. A member turn with no events for
  30 minutes (for example an unanswered approval) is stopped and fails the run.
- **Fallback needs error classification:** a turn's error kind comes from
  `players.ClassifyError`, which is still a stub returning `other`, so real quota
  errors do not trigger a fallback until it is written.

## Event stream and approvals

Connect to `ws://127.0.0.1:<port>/api/sessions/{sid}/events?after=<seq>` with browser
subprotocols `['orchestra', 'orchestra.token.' + launchToken]`. The server selects
`orchestra`. Native WebSocket clients may alternatively send the Bearer header.
The token is a subprotocol/header credential, never a query parameter.

Events keep the player event fields and add monotonic per-session `seq` and Unix
`timestamp`. `after=0` replays the whole session, then follows live events; an offset
beyond the last stored event is rejected. Save the last received `seq` to reconnect.
`message.user`, `permission.answered` and `session.changed` are application transcript events
alongside the normalized player events.

A socket disconnect does not cancel a turn. Multiple subscribers receive the same
stored events. A slow subscriber is disconnected with code 1013 and can replay;
it cannot stall the agent. Approvals are scoped to the session and pending request
ID. A request remains pending when the UI disappears; reconnect and answer it, or
cancel the session. Restart invalidates pending approval IDs.

## Storage and recovery

Default files are under `~/.orchestra/`:

- `orchestra.db`: projects, sessions, settings, authoritative event journal and
  atomic player-state snapshots.
- `sessions/<id>.jsonl`: readable transcript mirrors, repaired from the journal if
  missing or if the byte length disagrees with the durable journal. This is checked once
  after each start: at once for a session whose turn was interrupted, and for any other
  when it is opened or gets its next event. Until then a damaged file stays as it is.
  Complete same-size mirrors are not rewritten; this lightweight check does not detect
  same-length manual corruption.
- `server.lock`: OS-held single-server lock for that data directory. Closing/crashing
  the process releases it; the file itself can remain.

SQLite commits events and their player snapshots together, and commits terminal
session status with the terminal event. JSONL is a recoverable projection so a
crash between the two writes cannot lose the durable event. Transcripts contain
prompts, outputs and source context in ordinary local storage; keep the data folder
private. API client/key objects and launch tokens are excluded from snapshots.
Unchanged history is not serialized again for every text delta. Completed idle
players are evicted from memory and reconstructed from durable state on demand.

CLI players resume from the saved backend session ID. OpenRouter resumes from saved
conversation/history and accumulated usage. This durable resume is managed by the
server; standalone `orchestra chat -a openrouter --resume` remains unsupported.

After a clean server restart, completed conversations accept follow-up prompts with
their saved context. A turn running during an abrupt restart becomes `interrupted`.
It is never automatically rerun. Unanswered OpenRouter tool calls receive an
interruption result explaining that the tool may already have run.

**An abrupt server crash does not prove every CLI descendant stopped.** Inspect and
stop leftover agent/command processes before continuing an interrupted session.
After doing so, explicitly send `{"confirm_stopped":true}` to its cancel endpoint.
This acknowledges recovery, clears that session's saved blocked state and releases
only its own stale app writer lease. Then submit a new prompt to continue the
conversation. The confirmation does not itself stop an orphaned process.

Failed cleanup similarly records `cleanup_failed` and blocks overlapping project
turns. Its writer lease is retained and extended where possible until recovery is
confirmed. This applies to every agent. After each turn, Orchestra confirms that the
agent's Job Object (Windows) or process group (Linux and macOS) has no running
processes left. Any other result counts as failed cleanup, including a timeout. On
Windows, an agent that Windows won't put in a Job Object (for example because another
job on the computer forbids it) is stopped before it runs: the turn ends with an error
that says so, and nothing is blocked. A cancelled turn
also fails cleanup if the agent does not return within 45 seconds. On Linux and macOS,
Orchestra cannot see a process that deliberately moved itself to another process group
or session. On Windows, it cannot see a process that a system service started outside
the Job Object.

Each turn is saved as "cleanup pending" when it starts. That is removed only when
Orchestra saves that cleanup was confirmed, or when the user confirms it. If Orchestra
crashes first, or cannot save the result, the project stays blocked after a restart.
Confirming is refused (409) while a new turn is running in that session, or while an
agent that ignored cancellation is still running inside Orchestra. If that agent never
stops, restart Orchestra, then confirm. A relay fails if a turn's cleanup is not
confirmed, and a race does not count that entrant as finished.

Orchestra 0.1.0 can still open a data folder that a later version has used: a session's effort
is in a table of its own, which it doesn't know and doesn't touch. If a version ever has to
change the data so that older ones can't use it, it raises `PRAGMA user_version`, and versions
after 0.1.0 then refuse the folder and say why.

Older versions of Orchestra ignore this cleanup record. After going back to one, a
session that was still waiting for cleanup may not be blocked.

These checks cover agent turns, including commands run by the OpenRouter agent, and
Verify. Verify saves its own cleanup record before its command starts. If it cannot
confirm that the command's processes stopped, the session becomes `cleanup_failed`
and its folder stays blocked in the same way. Lease-renewal failures stop the turn even if writing the diagnostic also
fails. Native writer locks are cooperative; unrelated processes are not sandboxed.

The manager allows one turn per session and prevents concurrent turns in the same
or overlapping folders. It claims/renews/releases the existing engine writer lock;
no handoff event is emitted, so ending a chat never triggers automatic publishing.
Per-launch writer identities prevent silent reacquisition of another launch's lease.

## Verification

```powershell
cargo test --locked -p orchestra --lib app::
```

Tests use temporary stores,
repositories and fake players. The real local HTTP/WebSocket acceptance test
disconnects during a running turn, reconnects/replays, restarts the server and
submits a follow-up with the persisted backend ID. API-player snapshot tests cover
history/usage restore and interrupted tool repair. No real subscription or paid API
call is required. Manual console Ctrl+C, abrupt real-CLI crash cleanup, actual
provider resume and Linux/macOS acceptance remain separate checks.

History (Python version): verified on 2026-11-15 in an isolated Windows Python 3.12 environment with
Starlette 0.52.1, Uvicorn 0.54.0, websockets 16.1.1 and httpx 0.28.1: the full suite
ran 156 tests in 59.413 seconds (155 passed, one symlink-privilege skip), including
the Phase 4 UI/bootstrap/runtime checks. Browser acceptance uses a fake provider
over real HTTP/WebSocket and asserts clean server teardown. A wheel with bundled
UI assets was built and installed into an isolated target for static-shell,
bootstrap/authentication and runtime shutdown checks. No global installation or
OpenRouter credential setup is required. Native smoke and other acceptance limits
are recorded in CHECKPOINT.md; live provider acceptance remains pending.
