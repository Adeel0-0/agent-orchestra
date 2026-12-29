# Desktop window

Orchestra in a window of its own, made with Tauri 2. It runs the same server and page as
`orchestra ui` and adds a tray icon and the system's folder dialog. It is a trial for
[`docs/UI-FEATURES.md`](../docs/UI-FEATURES.md), D1.

```powershell
cd desktop
cargo build
.\target\debug\Orchestra.exe
```

- Closing the window hides it; agents go on. **Quit and stop agents** in the tray ends them.
- Starting it again shows the window that is already open.
- It uses the normal data folder, so stop `orchestra ui` first. To try it beside that, set
  `ORCHESTRA_DESKTOP_DATA` to an empty folder.
- `Orchestra.exe` starts `orchestra-desktop.exe` with a hidden console. Without it, every
  agent and Git command would open a console window. Keep the two files together.
- `cargo run` builds only the small starter, not the app itself. With `CARGO_TARGET_DIR` set,
  the two programs are in that folder instead.
- The page can't call Tauri. Links open in the browser, and only `http` and `https` ones.

This is a workspace of its own, so its crates stay out of the main `Cargo.lock`.

## Installer

`.github/scripts/installer.sh v1.2.3` (Git Bash on Windows) builds
`dist-release/orchestra-v1.2.3-windows-amd64-setup.exe` with Tauri's tool and NSIS. The workflow
"Release packages" does it too, and tries it: install, start, update while it runs, remove
(`.github/scripts/installer-test.ps1`).

- It installs for the current user, without administrator rights, into
  `%LOCALAPPDATA%\Orchestra`, with a Start menu entry. Removing it leaves `~/.orchestra` alone.
- If Orchestra runs during an update or removal, it asks and then ends it, with its agents
  (`installer/hooks.nsh`). With `/S` (silent) it ends it without asking.
- If WebView2 is missing, Microsoft's setup inside downloads it. Windows 11 has it.
- It isn't signed, so Windows warns before it starts.

Not done: updates, signing, system notifications, a remembered window size, and
opening an attached image at full size. Linux and macOS are not tried; before that, a
signal such as Ctrl+C must stop the agents there, as in `orchestra ui` (on Windows they
end with the app).
