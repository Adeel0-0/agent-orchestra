# Several agents in one folder

This is for agents or people that work in the same folder outside the app, each in its own terminal.
Orchestra keeps them from overwriting each other and commits only finished, tested work:

- **One writer at a time:** an agent claims the folder before editing. If several claim at once,
  exactly one gets it.
- **A shared log:** `.orchestra/events.jsonl`, which every agent and tool can read and add to.
- **Handoffs:** when an agent releases the folder with `--status complete`, a background program checks
  the work, commits it and, unless you turn that off, pushes it. It stops at the first step that fails.

> **Before you start the daemon:** `auto_push` is on by default. Set it to `false` in `orchestra.json` if
> finished work should stay on your computer.

## 1. Initialize in any project

```bash
orchestra init
```
This writes a starter `orchestra.json`. Keys you leave out keep their defaults, and `workspace_root` is resolved relative to the folder `orchestra` searched. A file that cannot be parsed stops every command with an error naming it. Unknown keys are currently ignored (strict validation is not implemented). YAML configs are not supported.

## 2. Claim before editing
```bash
orchestra claim AUTH-001 --agent claude --scope "OAuth2 token rotation" --lease 1800
```
Emits `AGENT_CLAIM` and creates `.orchestra/writer.lock`. Other agents are refused until the lease expires or the lock is released.

## 3. Check the state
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

## 4. Release and hand off
```bash
orchestra release --agent claude --status complete --summary "Implemented JWT rotation and 12 unit tests"
```
Emits `HANDOFF_REQUEST` with the status and the lock that was released, and removes the lock. The daemon ships a handoff only if it is `complete`, comes from the agent that held the lock, and arrives before the lease expired (`crates/orchestra/src/core/policy.rs`). `--status paused` and `--status failed` never ship; the daemon reports `PAUSED_CHECKPOINT` and leaves the work untouched.

## 5. Custom events and listening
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

## 6. Run the daemon
```bash
orchestra start --interval 2.0
```
Only one daemon runs per workspace: it holds an OS lock on `.orchestra/daemon.lock` while it runs (freed when it stops or dies), and a second `orchestra start` on the same workspace fails at once with `[FAILED] Another Orchestra daemon is already running in this workspace.` The lock needs a filesystem with working file locks; on one without them (some network shares), two daemons may not be kept apart.

The daemon:
1. Watches the configured paths for changes.
2. Reads new `HANDOFF_REQUEST` events, resuming from `.orchestra/daemon_cursor.json` after a restart. On its first start it skips existing history. A cursor that is unreadable, not a regular file, larger than 64 KiB, negative or past the end of the log counts as missing. If the log shrinks while the daemon runs (truncated or rotated), it resumes at the new end instead of replaying old handoffs.
3. Runs the pipeline once per approved handoff, holding the writer lock as `orchestra` so no agent starts editing mid-pipeline. A dirty tree with no handoff is only reported.
4. Commits on `main_branch` when verification passes. With `auto_push` it then fetches, rebases, pushes and moves each `sync_branches` entry forward on the remote (`git push origin main:<branch>`, no checkout). The first failing step stops the sync: a failed rebase is aborted, `GIT_SYNC_FAILED` names the step, and the state goes to `ERROR` until the next writer claims. With `auto_push`, a `remote`, `main_branch` or `sync_branches` value that is empty or starts with `-`, `+` or `:` (git would read it as an option, a force-push or a delete) stops the sync before anything is committed, with `GIT_SYNC_FAILED` step `config`. Agents can change where a remote points, even from another worktree, because all worktrees share the project's Git settings. So if the remote's address, or a setting that can send a push elsewhere (such as `core.sshCommand`), is no longer what it was when the daemon started, it pushes nothing and `GIT_SYNC_FAILED` names step `remote`. Check the change it reports, then restart the daemon to accept it.

## Pipeline commands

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
