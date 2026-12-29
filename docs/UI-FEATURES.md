# UI and desktop feature list

Researched 2026-12-27. The owner then asked for the basic fixes and a window to try.

**Built so far:** F1 to F5, F7 in the message box, F14, and the queue half of C1. Of C6,
the Up arrow works and drafts are not kept. D1, D5, F6 and the installer of D2
are in [`desktop/`](../desktop/README.md), for Windows. Everything else is a proposal.

**Goal:** a real desktop app that matches T3 Code and Claude Code Desktop in daily use,
plus the things their users keep asking for.

**Sizes:** S = one small change, M = one pull request, L = several pull requests.
**"?"** means I did not find it in the documentation I read, not that it is missing.

## 1. Desktop or web?

The plan says desktop (`PLAN.md`, decision D2). What ships today is a local server that
opens a browser tab. The first Python version had its own window, and the Go port dropped
it (`WINDOW.md`). The Rust program copied Go.

D2 rejected Tauri only because Rust was not installed. That reason is gone.

| Option | For | Against |
|---|---|---|
| **Tauri 2 (chosen by the owner, 2026-12-27)** | Rust, like our backend. Uses the WebView2 that Windows 11 already has. Tray, installer, updater and folder dialogs exist. Our React UI and server stay | New crates to approve. On Linux it needs the system's WebKitGTK, so the single static file no longer works there |
| `wry` + `tao` directly | Fewer crates | We build the tray, installer and updater ourselves |
| Electron | Same browser everywhere. T3 Code uses it | Ships a whole browser. Hacker News users complain about this again and again |

Checked: Tauri 2.13.1 needs Rust 1.92 and we pin 1.100.1, and the window in `desktop/`
works on Windows. There it needs about 185 more crates than the 91 of the command line
program. Five are MPL-2.0
(`cssparser`, `cssparser-macros`, `dtoa-short`, `option-ext`, `selectors`), which asks us
to publish changes to those files only; the others have permissive licenses. Not checked:
Linux, macOS, a release build and its size.

**Signing:** an unsigned Windows app shows a SmartScreen warning when it is downloaded.
A certificate no longer removes that at once: since 2024, both kinds build up reputation
over time.

## 2. Fix first: what is wrong with the current UI

All found in our code or in the owner's screenshot.

| # | Problem | Where | Size |
|---|---|---|---|
| F1 | A scrollbar stands in the middle of the start screen | `.welcome` is 540px wide and scrolls itself, `web/src/styles.css:475` | S |
| F2 | Text is tiny: 77 of 118 font sizes are 11px or less, 14 of them 9px | `styles.css` | S |
| F3 | A Mac `⌘` symbol shows on Windows, and it names no shortcut | `web/src/App.tsx`, Open folder button | S |
| F4 | An empty Changes panel takes 330px before a project is open | `App.tsx` | S |
| F5 | **The message box is locked while the agent works.** No typing, queueing or steering | `disabled={busy}` in `App.tsx` | M |
| F6 | Open folder asks for a typed path; there is no folder dialog | `WINDOW.md` | with D1 |
| F7 | The model picker is a plain text field with browser suggestions | `App.tsx` | M |
| F8 | Code in replies has no colors and no copy button | `web/src/Transcript.tsx` | M |
| F9 | Markdown tables and task lists show as raw text (no GFM support) | `Transcript.tsx` | S |
| F10 | The diff is plain text: no line numbers, colors by language, or side by side view | `web/src/DiffPane.tsx` | M |
| F11 | New files are listed, but their contents can't be seen | `DiffPane.tsx` | M |
| F12 | Sessions can't be renamed, archived or deleted | no server route | M |
| F13 | The permission mode is only a label once a session runs | `App.tsx` | M |
| F14 | Replies are signed "Orchestra", not the agent and model that wrote them | `Transcript.tsx` | S |
| F15 | An agent that isn't set up shows a command to copy, not a button that does it | start screen | M |

F8, F9 and F10 probably need npm packages, which need the owner's approval.

## 3. The desktop app itself

| # | Feature | T3 Code | Claude Desktop | Size |
|---|---|---|---|---|
| D1 | Own window, icon, one running copy, remembered size, system folder dialog | Yes | Yes | L |
| D2 | Installer and Start menu entry | Yes, also `winget` | Yes | M |
| D3 | Automatic updates | Yes | Yes | M |
| D4 | System notifications for "finished" and "needs you"; a click opens the session | Yes | Yes | S |
| D5 | Tray icon: what runs, what waits, quit. Agents continue when the window closes | Asked for ([74 votes](https://github.com/pingdotgg/t3code/discussions/6889)) | Asked for ([194](https://github.com/anthropics/claude-code/issues/16082)) | M |
| D6 | Several windows, pop out a panel | Asked for ([72](https://github.com/pingdotgg/t3code/discussions/6740)) | Yes | M |
| D7 | Open with Orchestra from Explorer | ? | ? | S |

We already have browser notifications. D4 moves them to the system.

## 4. Features to match

"Partly" in the first column means we have some of it.

### Writing to the agent

| # | Feature | Us | T3 Code | Claude Desktop | Size |
|---|---|---|---|---|---|
| C1 | Queue a message, or steer the running turn | No | Yes, both | Steer | M |
| C2 | `@` to mention files | No | Files as chips; `@` for sessions, projects, models | Yes | M |
| C3 | Attach any file, drag and drop | Images only | Yes | Yes | M |
| C4 | The agent's own slash commands and skills | No, five of ours | Yes | Yes | M |
| C5 | Pickers for model, effort and permissions, with shortcuts; remember the last choice | Partly | Yes | Yes | M |
| C6 | Up arrow recalls earlier prompts; drafts are kept | No | Yes | ? | S |
| C7 | Edit an earlier message and go back, with or without the files | No | Yes | ? | L |
| C8 | Quote part of a reply | No | Yes | ? | S |
| C9 | Plan mode with an approval step | No | Yes | Yes | M |
| C10 | Suggested next prompt | No | Yes | Yes | M |
| C11 | Voice input | No | Yes | Yes, calls | L |

### Reading what the agent did

| # | Feature | Us | T3 Code | Claude Desktop | Size |
|---|---|---|---|---|---|
| R1 | Tool calls grouped into one short line, with detail levels | Cards only | Yes | Yes, three views | M |
| R2 | The agent's task list stays visible | No | Asked for | Yes | M |
| R3 | Subagents: see each one's work | No | Yes | Yes | L |
| R4 | Search in this conversation (`Ctrl+F`) | No | Yes | ? | S |
| R5 | Mermaid diagrams and math | No | Math | Asked for ([62](https://github.com/anthropics/claude-code/issues/52517)) | M |
| R6 | Side question that doesn't disturb the main chat | No | Yes | Yes | M |

### Sessions and projects

| # | Feature | Us | T3 Code | Claude Desktop | Size |
|---|---|---|---|---|---|
| S1 | Sessions of all projects in one list: needs you, working, done | One project at a time | Yes | Yes | M |
| S2 | Rename, archive, pin, undo | No | Yes | Yes, no pin found | M |
| S3 | Command palette (`Ctrl+K`) for everything | Projects only | Yes | ? | M |
| S4 | Split view with several sessions | No | Asked for ([60](https://github.com/pingdotgg/t3code/discussions/6746)) | Yes | M |
| S5 | Import conversations from Claude Code and Codex | No | Yes | Claude only | L |
| S6 | Continue a chat with another agent | New session | Yes | No, Claude only | L |
| S7 | Scheduled tasks | No | Yes | Yes | L |

### Reviewing and shipping

| # | Feature | Us | T3 Code | Claude Desktop | Size |
|---|---|---|---|---|---|
| G1 | Comment on diff lines and send all comments at once | No | Yes | Yes | M |
| G2 | Choose what to compare: last turn, uncommitted, branch, one commit | Session start only | Yes | ? | M |
| G3 | Commit, merge back, discard, open a PR | **Yes** | Yes | Yes | - |
| G4 | PR status and CI checks; let the agent fix failures | No | Yes | Yes | L |
| G5 | Choose the base branch; copy ignored files such as `.env` into worktrees | No | Base branch | Copy file; base branch [asked for](https://github.com/anthropics/claude-code/issues/23622) | M |
| G6 | Terminal | No | Yes | Yes | L |
| G7 | File viewer and small edits; open in VS Code | No | Yes | Yes | L |
| G8 | Browser preview; click an element to point the agent at it | No | Yes | Yes | L |

### Settings

| # | Feature | Us | T3 Code | Claude Desktop | Size |
|---|---|---|---|---|---|
| T1 | Context meter and plan limits with reset times | Tokens per turn only | Yes | Yes | M |
| T2 | Light, dark, custom themes | Light and dark | Yes | Custom [asked for](https://github.com/anthropics/claude-code/issues/79305) | M |
| T3 | Shortcut list and editor | No | Yes | List | M |
| T4 | Font size, and Enter or Ctrl+Enter to send | No | Send key | Both were asked for | S |
| T5 | Manage MCP servers and skills for all agents | No | Yes | Claude only | L |
| T6 | Use from a phone or another computer | No | Yes | Yes | L |

`PLAN.md` section 8 said no editor and no terminal before Phase 7, to avoid building an IDE.
G6 and G7 change that, so they need a decision.

## 5. What people keep asking for

Votes are thumbs-up on GitHub on 2026-12-27. Some of these are closed, which does not
always mean they were built.

| Need | Evidence | What we could build |
|---|---|---|
| **Don't stop at a usage limit** | [Codex: continue after the reset, 93](https://github.com/openai/codex/issues/28931); [limits draining, 363](https://github.com/openai/codex/issues/28879) | **N1** Wait and continue at the reset time, or hand over to another agent. We have the fallback setting for runs |
| **Always see limits and context** | [Codex context display removed, 176](https://github.com/openai/codex/issues/23794); [T3 context per thread, 66](https://github.com/pingdotgg/t3code/discussions/14404); [T3 cost per thread, 57](https://github.com/pingdotgg/t3code/discussions/13073) | **N2** One bar with every subscription, its reset time, and the session's context and cost |
| **Several accounts** | [Claude Desktop, 1269](https://github.com/anthropics/claude-code/issues/18435), the most wanted item I found | **N3** Profiles for work and personal use, never to get around a plan's limits. Check each vendor's terms first |
| **Several repositories in one project** | [T3, 175](https://github.com/pingdotgg/t3code/discussions/7041), its top idea; [Codex, 57](https://github.com/openai/codex/issues/11956) | **N4** A project with more than one folder |
| **Same history in terminal and app** | [Claude, 168](https://github.com/anthropics/claude-code/issues/28791) | **N5** `orchestra chat` and the window share sessions |
| **Keep many sessions tidy** | [T3 spaces, 92](https://github.com/pingdotgg/t3code/discussions/6733); [T3 groups, 82](https://github.com/pingdotgg/t3code/discussions/11998); Theo of T3 [lists it as a gap](https://x.com/theo/status/2130029602651426821) | **N6** Groups, after S1 and S2 |
| **WSL** | [T3, 135](https://github.com/pingdotgg/t3code/issues/192); [Claude, 82](https://github.com/anthropics/claude-code/issues/49933) | **N7** Run agents inside WSL |
| **Fast, small, simple** | [Hacker News](https://news.ycombinator.com/item?id=48102087): "They all do way too much. I just want it to load fast" | **N8** A size and speed limit checked in CI, and advanced parts hidden until used |
| **Privacy** | [T3 telemetry, 37](https://github.com/pingdotgg/t3code/issues/4123), [45](https://github.com/pingdotgg/t3code/discussions/42288) | **N9** No telemetry, stated on the start screen |
| **Consistent and discoverable** | [A T3 user's list](https://x.com/robinebers/status/2038032824452931985): uneven control sizes, forgotten model, hidden shortcuts, messy output | **N10** One set of controls, shortcuts shown in tooltips, tool calls folded by default |

### Where we can be better

- **Relay:** one agent writes, another reviews, for several rounds. We have it. I did not
  find a ready-made version in the T3 or Claude pages I read. Put it on the start screen
  rather than behind "New run".
- **Race:** several agents, same prompt. T3 can start this too, so ours should win on the
  **comparison**: diffs, test results, cost and time side by side, then "keep this one".
- **Proof:** show "verified" with the command and its result on each session.
- **Size:** our packages are 4 to 5 MB to download.

## 6. Suggested order

1. **Make it usable:** F1 to F5, F7, F12, F14, C1, C6. No desktop work needed.
2. **Make it a desktop app:** D1, D2, D4, D5, F6, F15. **First public release.** Updates
   (D3) and signing come with it or right after.
3. **Make it good every day:** F8 to F11, F13, C2 to C5, C9, R1, R2, S1 to S3, G1, G2, T1, T3, T4.
4. **Stand out:** N1, N2, race comparison, relay on the start screen, N8, N9.
5. **Large parts, one at a time:** G4 to G8, S5 to S7, N3, N4, N7, R3, C7, T5, T6.

**Leave out for now:** voice, phone apps, pets and effects, a plugin store, a full editor.

Features were paused for the Rust move. Step 1 is mostly the shared page in `web/`, but C1
and F12 also need server work. Do that in Rust only, after the switch, so it isn't written
twice.

## 7. Sources and limits

- T3 Code: [README](https://github.com/pingdotgg/t3code) and
  [user docs](https://github.com/pingdotgg/t3code/tree/main/docs/user), its issues and its
  Ideas board. T3 Code's source is MIT, so we may reuse code with its license notice, but
  not its name, logo or look.
- Claude Code Desktop: [documentation](https://code.claude.com/docs/en/desktop) and
  [scheduled tasks](https://code.claude.com/docs/en/desktop-scheduled-tasks). The middle part
  of the main page was read as a summary.
- Codex app: issues only, not its documentation.
- [Tauri: signing on Windows](https://v2.tauri.app/distribute/sign/windows/).
- X: search results only. Hacker News: comments read directly.
- **Reddit could not be read.** It blocks our search tool, so no Reddit opinions are here.
- I did not run T3 Code or Claude Desktop side by side with ours.
