# 🎻 Agent Orchestra

> **Your own coding-agent app, plus a safety engine for several agents sharing one repository.**
> Use your ChatGPT Plus (Codex), Claude (Claude Code), Google AI Pro (Antigravity) or any OpenRouter model to read, edit and test code in a project folder, from the terminal or a browser workspace. One Go binary, no runtime to install.

---

## 🌟 What it does

**The app.** Open a project folder, pick an agent, and chat with it while it works in your code. Orchestra drives the official agent CLIs with the logins you already have, so subscriptions are used directly with no API keys (OpenRouter is the exception: it uses your OpenRouter key, kept in the OS keyring). Every conversation is saved, so you can close the workspace, reopen it and continue.

**The engine.** When several agents (or people) work in one checkout, Orchestra stops them overwriting each other and only commits finished, tested work:
- **Single-writer lock**: an agent claims the folder before editing; claims are atomic across processes, so if several agents claim at once exactly one wins.
- **Event bus**: an append-only `events.jsonl` that every agent and tool can read and write.
- **Handoff pipeline**: when an agent releases the lock with `--status complete`, the daemon verifies the work, commits it, and (if enabled) rebases, pushes and fast-forwards other branches. It stops at the first failing step and never ships paused or failed work.

---

## 🚀 Quickstart

Build (Go 1.22 or newer):

```bash
go build ./cmd/orchestra
```

On Windows this produces `orchestra.exe`. Or install it onto your `PATH`:

```bash
go install github.com/Adeel0-0/agent-orchestra/cmd/orchestra@latest
```

Then:

```bash
orchestra doctor      # which agents are installed and signed in
orchestra             # open the workspace in your browser
orchestra shortcut    # add "Agent Orchestra" to the Start menu / app menu
orchestra version
```

`orchestra shortcut` adds a launcher that opens the workspace like a desktop app: a Start menu entry on Windows, an app-menu entry on Linux (`~/.local/share/applications`), and `~/Applications/Agent Orchestra.command` on macOS. It points at the `orchestra` you ran it with, so install first (`go install ...`) rather than using `go run`. The launcher opens a terminal window that keeps the local server running; close it to stop Orchestra. `orchestra shortcut --remove` takes it away again.

**Images:** paste or drop up to 4 screenshots (PNG, JPEG, GIF or WebP, 5 MB each) into the message box of the browser workspace. Codex, Claude Code and OpenRouter vision models receive them; Antigravity cannot, and says so. Images are stored in Orchestra's data folder (`~/.orchestra/attachments/`), never in your project, and are not deleted automatically yet. OpenRouter re-sends only the most recent message's images on later requests.

### Release builds

`go run ./tools/release -version v1.2.3` cross-compiles Orchestra for Windows, Linux and macOS (amd64 and arm64, no cgo) into `dist-release/`, with the browser workspace embedded and a `SHA256SUMS` file. It only builds; publishing them (for example with `gh release create`) is a separate step. Run `cd web; npm run build` first if the UI changed.

**Rust packages (not released yet):** the Rust program that will replace this one can't be built for every system on one computer. The GitHub workflow "Rust packages" (Actions, Run workflow, enter a version) builds and tries all six on their own systems and keeps them with a `SHA256SUMS` file for 30 days. Each is one file that needs nothing installed. The files and the program have the same names as Go's, so give a build that you only want to try a version such as `v1.2.3-rust.1` (`orchestra version` shows it), and keep it in a folder of its own. After downloading on Linux or macOS, run `chmod +x` on it; macOS also blocks downloaded programs that aren't signed until `xattr -d com.apple.quarantine <file>`. For this computer's system only: `.github/scripts/package.sh v1.2.3 <Rust target>`, which writes to `dist-release/rust/`.

The workspace has projects and sessions, a streaming chat with approval buttons, agent and model selection, a diff of changed files, settings and light/dark themes. Type or paste the project folder path (there is no native folder picker yet). It runs on a private `127.0.0.1` port; Ctrl+C in the terminal stops it and the agents. Reloading the page needs a fresh launch, because the one-use bootstrap link has been spent. See [docs/WINDOW.md](docs/WINDOW.md).

The agent CLIs must already be installed and signed in:

| Agent (`-a`) | Account | Needs |
|---|---|---|
| `codex` (default) | ChatGPT Plus / Pro | `npm install -g @openai/codex`, then `codex login` |
| `antigravity` | Google AI Pro / Ultra | Antigravity CLI (`agy`), signed in once interactively |
| `claude` | Claude Pro / Max | Claude Code, signed in |
| `openrouter` | OpenRouter account | `orchestra openrouter-key`, then pick a model with `orchestra models` |

---

## 💬 Chat from the terminal

```bash
orchestra chat "explain this repo"                   # one turn with Codex in the current folder
orchestra chat -a claude -C ../app                   # a conversation with Claude Code in another folder
orchestra chat -r <session-id> "and now add tests"   # continue a previous session
orchestra chat -a openrouter -m <model-id>           # Orchestra's own agent loop on an OpenRouter model
```

`-p` sets what the agent may do: `read-only`, `edit` (default) or `full` (no limits). `--json` prints the event stream instead of formatted text. Ctrl+C stops the current turn and the processes the agent started. If Orchestra can't confirm that they stopped, it shows a warning and exits with code 1. Stop any leftover processes before you use that folder again. (On Linux and macOS, it can't see a process that deliberately detached itself.)

What `edit` means for each agent, checked against the real CLIs on 2026-11-21:

| Agent | `edit` uses | Edits files | Runs commands |
|---|---|---|---|
| Codex | `codex app-server`, sandbox `workspace-write`, approvals `untrusted` | yes, asks first | asks first, then runs in Codex's sandbox |
| Antigravity | `--sandbox` | yes | yes, in Antigravity's sandbox |
| Claude Code | `--permission-mode auto` | yes | yes, **not sandboxed**; Claude Code's own safety checker blocks risky actions (its sandbox is not available on Windows) |
| OpenRouter | Orchestra's own policy | yes | asks first |

`read-only` maps to each CLI's plan or read-only mode; `full` turns off every check. OpenRouter details: [docs/OPENROUTER.md](docs/OPENROUTER.md).

Codex runs through its app server (`codex app-server`, checked with codex-cli 0.166.0 on 2026-11-29), so in `edit` it asks before each command or file change it does not consider safe, and you approve or deny it in the terminal or the browser workspace. `read-only` never asks (anything outside the read-only sandbox is refused), as before. Orchestra checks that Codex really applied the requested sandbox and approval policy and refuses to start the turn if it did not (for example if `~/.codex/config.toml` overrides them). In a terminal without a keyboard attached (scripts, pipes) every request is denied. Codex on Windows often writes files with a PowerShell command, so file edits usually appear as command approvals. The app server is experimental in Codex; if an update breaks it, set `ORCHESTRA_CODEX_TRANSPORT=exec` to go back to `codex exec`, which never asks.

---

## 🛠️ Coordinating several agents

### 1. Initialize in any project

```bash
orchestra init
```
This writes a starter `orchestra.json`. Keys you leave out keep their defaults, and `workspace_root` is resolved relative to the folder `orchestra` searched. A file that cannot be parsed stops every command with an error naming it. Unknown keys are currently ignored (strict validation is not implemented). YAML configs are not supported.

### 2. Claim before editing
```bash
orchestra claim AUTH-001 --agent claude --scope "OAuth2 token rotation" --lease 1800
```
Emits `AGENT_CLAIM` and creates `.orchestra/writer.lock`. Other agents are refused until the lease expires or the lock is released.

### 3. Check the state
```bash
orchestra status
```
```text
=== AGENT ORCHESTRA STATUS ===
State:        WRITER_ACTIVE
Is Locked:    True
  Task:       AUTH-001
  Agent:      claude
  Scope:      OAuth2 token rotation
Git Branch:   main (HEAD: 732d0dc)
Git Clean:    False (3 changed files)
Latest Event: AGENT_CLAIM by claude
```
`orchestra status --json` prints the same as JSON.

### 4. Release and hand off
```bash
orchestra release --agent claude --status complete --summary "Implemented JWT rotation and 12 unit tests"
```
Emits `HANDOFF_REQUEST` with the status and the lock that was released, and removes the lock. The daemon ships a handoff only if it is `complete`, comes from the agent that held the lock, and arrives before the lease expired (`internal/policy`). `--status paused` and `--status failed` never ship; the daemon reports `PAUSED_CHECKPOINT` and leaves the work untouched.

### 5. Custom events and listening
```bash
orchestra emit REVIEW_VERDICT '{"task_id": "AUTH-001", "accepted": true}' --agent codex
orchestra listen
```
```text
[LISTEN] Listening to Agent Orchestra event bus (Ctrl+C to stop)...
[AGENT_CLAIM] (claude) -> {"scope": "OAuth2 token rotation", "task_id": "AUTH-001"}
[HANDOFF_REQUEST] (claude) -> {"status": "complete", "task_id": "AUTH-001"}
[VERIFICATION_STARTED] (orchestra) -> {"command": "python scripts/example_verifier.py"}
[GIT_COMMITTED] (orchestra) -> {"commit_message": "chore(orchestra): automated multi-agent handoff sync"}
```

### 6. Run the daemon
```bash
orchestra start --interval 2.0
```
Only one daemon runs per workspace: it holds an OS lock on `.orchestra/daemon.lock` while it runs (freed when it stops or dies), and a second `orchestra start` on the same workspace fails at once with `[FAILED] Another Orchestra daemon is already running in this workspace.` The lock needs a filesystem with working file locks; on one without them (some network shares), two daemons may not be kept apart.

The daemon:
1. Watches the configured paths for changes.
2. Reads new `HANDOFF_REQUEST` events, resuming from `.orchestra/daemon_cursor.json` after a restart. On its first start it skips existing history. A cursor that is unreadable, not a regular file, larger than 64 KiB, negative or past the end of the log counts as missing. If the log shrinks while the daemon runs (truncated or rotated), it resumes at the new end instead of replaying old handoffs.
3. Runs the pipeline once per approved handoff, holding the writer lock as `orchestra` so no agent starts editing mid-pipeline. A dirty tree with no handoff is only reported.
4. Commits on `main_branch` when verification passes. With `auto_push` it then fetches, rebases, pushes and moves each `sync_branches` entry forward on the remote (`git push origin main:<branch>`, no checkout). The first failing step stops the sync: a failed rebase is aborted, `GIT_SYNC_FAILED` names the step, and the state goes to `ERROR` until the next writer claims. With `auto_push`, a `remote`, `main_branch` or `sync_branches` value that is empty or starts with `-`, `+` or `:` (git would read it as an option, a force-push or a delete) stops the sync before anything is committed, with `GIT_SYNC_FAILED` step `config`. Agents can change where a remote points, even from another worktree, because all worktrees share the project's Git settings. So if the remote's address, or a setting that can send a push elsewhere (such as `core.sshCommand`), is no longer what it was when the daemon started, it pushes nothing and `GIT_SYNC_FAILED` names step `remote`. Check the change it reports, then restart the daemon to accept it.

### Pipeline commands

The pipeline runs shell commands you configure; the example scripts in `scripts/` are Python, but any command works:

```json
{
  "pipeline": {
    "verify_command": "python scripts/example_verifier.py",
    "post_sync_command": "python scripts/example_notifier.py",
    "on_error_command": null
  }
}
```

`orchestra run scripts/example_verifier.py` runs a script through the same runner (`.py` files use `python`, `python3` or `py -3` from `PATH`). Commands time out after 300 seconds; a timeout kills the command and everything it started. When a command ends, anything it left running in the background is also stopped. If Orchestra can't confirm that everything stopped, the command counts as failed: the pipeline doesn't commit or push, and `orchestra run` exits with code 1 instead of 0. JSON printed by the command is captured in the `VERIFICATION_RESULT` event.

---

## 🧭 Local API

`orchestra serve` starts only the protected HTTP/WebSocket API on a random `127.0.0.1` port and prints its URL and a private launch token. See [docs/LOCAL-API.md](docs/LOCAL-API.md). Data lives in `~/.orchestra` (`--data-dir` picks another folder): an SQLite journal of every session plus readable JSONL transcripts.

---

## 🧪 Tests

```bash
go vet ./...
go test ./...
```

The UI (React, in `web/`) builds into `internal/webui/dist`, which the binary embeds:

```bash
cd web
npm ci
npm run build
npm test                 # unit tests
npx playwright test      # browser test against the Go fixture server (internal/app/uifixture)
                         # or the program that ORCHESTRA_E2E_FIXTURE names, such as Rust's
                         # (cargo build -p orchestra --example ui_fixture)
```

**CI** (`.github/workflows/ci.yml`) runs all of this on every pull request and on `main`:

- `go vet` and `go test` on Windows and Linux with the Go version from `go.mod` (1.22). macOS is built and vetted from Linux, but its tests no longer run in CI (GitHub's macOS runners kept cancelling jobs). On Windows the Go tests run as four parts at the same time (`.github/scripts/go-test-part.sh`). Current macOS refuses binaries built by Go 1.22, so on a Mac build with a recent Go
- the UI unit tests and build on Linux, and a check that the committed `internal/webui/dist` matches the source (rebuild and commit it when the UI changes)
- the browser tests on Windows with Microsoft Edge, with the Go and with the Rust server; failure screenshots are uploaded as an artifact

Tests use throwaway repositories, recorded real CLI output and fake agents; they never use real API credentials or credits.

---

## 📜 License
MIT License. Created by Syed Mohammad Adeel.
