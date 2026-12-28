# Orchestra from the terminal

In these examples the program is called `orchestra`. If you downloaded it, rename the file to that
(on Windows `orchestra.exe`) and put it into a folder on your `PATH`.

```bash
orchestra             # open the app in your browser
orchestra doctor      # which agents are installed and signed in
orchestra shortcut    # add "Agent Orchestra" to the Start menu / app menu
orchestra version
orchestra --help      # every command
```

`orchestra shortcut` adds a launcher that opens the workspace like a desktop app: a Start menu entry on Windows, an app-menu entry on Linux (`~/.local/share/applications`), and `~/Applications/Agent Orchestra.command` on macOS. It points at the `orchestra` you ran it with, so install it first, and don't delete that program afterwards. The launcher opens a terminal window that keeps the local server running; close it to stop Orchestra. `orchestra shortcut --remove` takes it away again.

`orchestra serve` starts only the protected HTTP and WebSocket API, without the page
([LOCAL-API.md](LOCAL-API.md)). Orchestra keeps its data in `~/.orchestra`: a database of every session
and readable transcripts. `--data-dir` of `serve` and `ui` picks another folder.

## Chat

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

`read-only` maps to each CLI's plan or read-only mode; `full` turns off every check. OpenRouter details: [OPENROUTER.md](OPENROUTER.md).

Codex runs through its app server (`codex app-server`, checked with codex-cli 0.166.0 on 2026-11-29), so in `edit` it asks before each command or file change it does not consider safe, and you approve or deny it in the terminal or the browser workspace. `read-only` never asks (anything outside the read-only sandbox is refused), as before. Orchestra checks that Codex really applied the requested sandbox and approval policy and refuses to start the turn if it did not (for example if `~/.codex/config.toml` overrides them). In a terminal without a keyboard attached (scripts, pipes) every request is denied. Codex on Windows often writes files with a PowerShell command, so file edits usually appear as command approvals. The app server is experimental in Codex; if an update breaks it, set `ORCHESTRA_CODEX_TRANSPORT=exec` to go back to `codex exec`, which never asks.
