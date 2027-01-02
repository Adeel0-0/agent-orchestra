# The app

Run `orchestra` (or `orchestra ui`). The server starts on a random IPv4 loopback
port and the workspace opens in your default browser. The built UI is embedded in
the program; after changing `web/`, rebuild it with `cd web; npm ci; npm run build`
(output goes to `web/dist`) and rebuild the binary. `--browser` is accepted
and changes nothing. On Windows, the installer gives it a window of
its own ([`desktop/`](../desktop/README.md)).

**Open folder** opens the system's folder window, in front of the browser. Over SSH, or on a
Linux desktop without `zenity` or `kdialog`, the page asks for the full path instead. Choose an installed agent and, for
OpenRouter, a tools-capable model. Start a session or type your first prompt. The
left rail keeps projects and durable sessions, the center streams text/tool cards
and inline approvals, and the right pane shows tracked diffs against the session's
starting commit. Untracked filenames are listed but their contents are not loaded.
**Allow edit / Allow command** grants one action; a request that reaches further says so on
its button. **Deny** rejects it. How often an agent asks depends on the agent and the access
level, and Codex, Claude Code and Antigravity never ask at "Read only"; each new session says
how its agent behaves. **Stop**
cancels a turn. Messages written while the agent works wait above the message box and
are sent one by one when a turn ends well; after **Stop** or a failed turn they wait for
**Send now**. They are kept in this window only, for the open session: closing or
reloading it loses them. Selecting another agent or model starts a fresh session on send.

**Images:** paste or drop up to 4 pictures (PNG, JPEG, GIF or WebP, 5 MB each) into the message
box. Codex, Claude Code and OpenRouter models that can see pictures receive them; Antigravity
cannot, and says so. They are stored in Orchestra's data folder (`~/.orchestra/attachments/`),
never in your project, and are not deleted automatically yet. OpenRouter gets only the newest
message's pictures again on later requests.

Settings provide appearance, default agent and default permissions. API keys are
never entered into this window: use `orchestra openrouter-key` privately in a
terminal. Credit/model access still needs
live acceptance. The first-run health check reports available CLIs and setup hints.

**Agent, model, access:** the buttons under the message box open menus. The models and how long
each can think come from the agent itself; any other name can be typed. In a conversation a
change holds from the next message, and the conversation shows from where on. A running turn goes
on as it began. If the server refuses a change, the message isn't sent, and queued messages wait
until you send them. Only another agent starts a new session.

**Answers:** code has its language, colours, **Copy**, and **Wrap lines** when a line is long;
the line under a finished turn has **Copy** for the agent's last words as Markdown. **Try again**
sends your last message once more, with its pictures. **Edit and send again** puts it into the
message box first; a draft that was there comes back after sending. Both make a new message:
what the agent did before stays. Point at a turn to see its times. Agents' words are never run
as HTML and load nothing from elsewhere; hidden characters in code are shown, and copied as
shown. The old look draws tables and code, without the buttons.

**Sessions and projects:** point at one in the sidebar and press **…** beside it. **Rename** a
session in its place. **Archive** takes it out of the list, into **Archived** below; a new message
or **Back to the list** brings it back. **Delete** removes the conversation and its pictures for
good, after a question; your files stay, and so does what the agent's own program keeps. A session
with a separate copy has to be merged or discarded first, and one of a race or a relay can only
be archived. **Remove from the list** hides a project; open its folder again and everything is
back. None of this is possible while an agent works there. Only the new look has these menus.

**Needs you** in the sidebar and the line under the conversation list what waits in every
project: requests first, then blocked, failed and finished work. The page asks the server for
it every 3 seconds while an agent works, else every 20, and when the window gets the focus.
Nothing in the sidebar moves while the pointer or the keyboard is in it. Text and images that
weren't sent stay with their session, in this window only.

**The look:** a new session, a race and a relay are pages: write the task, press **Start**, and
the session begins with it. A page is left with Escape, which never stops an agent. **Search**
(Ctrl+K) finds sessions and runs of all projects, projects and actions; the search in the list
looks inside the sessions. The two typefaces (Schibsted Grotesk and Martian Mono, SIL Open Font
License 1.1) are in `web/src/fonts`. **Old look** in Settings goes back to the look before it.

The theme and the look are remembered in two cookies of `127.0.0.1` (`web/src/kept.ts`), because
every start has another port and the browser's storage belongs to one. Every other program that
serves pages on this computer can read them, so nothing else may be kept there. Notifications
have to be turned on again after each start: the browser gives its permission to one port.

| Shortcut | Action |
| --- | --- |
| Ctrl+O | Open folder |
| Ctrl+N | New session |
| F8 | The next thing that needs you, in any project. A request opens over the chat |
| A / D | Allow / deny the request that has the focus. A lasting or unknown one has no key |
| Alt+Left | Back to where you were, after F8 went to another session |
| Ctrl+K | Search sessions, projects and actions |
| Ctrl+Shift+P | Focus agent selection |
| Ctrl+, | Settings |
| Escape | Close a dialog, or stop a running turn |
| Enter / Shift+Enter | Send / newline |
| Up / Down in an empty message box | Earlier messages of this session |

macOS command-key equivalents are accepted by the frontend, but macOS/Linux native
acceptance remains pending. Themes follow the OS by default and can be set to
light/dark. Side panels can be toggled on narrower windows.

The launcher passes a separate one-use, 60-second nonce in a URL fragment. The page
removes it immediately and exchanges it for an API token held only in page memory.
Neither token is stored in browser storage or cookies. Reloading/new tabs require
a fresh launch; the reconnect screen explains this. If no browser can be opened,
the one-use address is printed in the terminal instead. APIs retain exact
Host/Origin and Bearer/WebSocket-token checks. See [bootstrap details](PHASE4-BOOTSTRAP.md).

The server keeps running in its terminal until Ctrl+C, which cancels running
turns and kills their process trees before exiting. Closing the browser tab does
not stop it. Failed process cleanup still requires the existing
inspect/stop/recover confirmation.

This phase uses the selected folder directly. Isolated worktrees, commit/discard,
merge and PR controls belong to Phase 5 and are not included. Commands with
approval/full access remain ordinary OS commands, not an operating-system sandbox.

## Offline verification

```powershell
cargo test --workspace --locked
cd web
npm ci
npm run build
npm test
npm run test:e2e
```

The browser test starts a fixture server (`crates/orchestra/examples/ui_fixture.rs`)
and uses installed Edge headlessly, a temporary Git project and an offline fake
player over real HTTP/WebSocket. It covers cold start, folder
selection, prompt/approval/edit/diff, a new model session, denial, reconnect/replay,
delayed old-session diff rejection, themes and narrow layout. Its fixture must
exit cleanly. Backend tests cover nonce expiry/replay/concurrent consumption,
Origin/body limits and public-shell boundaries. Runtime tests start and stop a real
server. No paid model or subscription run is part of these checks. The browser test
passed against the Go server on 2026-11-23.

Real provider/keyring acceptance, manual console Ctrl+C, abrupt real-CLI crashes
and Linux/macOS acceptance remain separate. Exact results and native smoke details
are recorded in `CHECKPOINT.md`.
