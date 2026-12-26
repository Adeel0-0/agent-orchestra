# Desktop window (prototype)

Orchestra in a window of its own, made with Tauri 2. It runs the same server and page as
`orchestra ui` and adds a tray icon and the system's folder dialog. It is a trial for
[`docs/UI-FEATURES.md`](../docs/UI-FEATURES.md), D1, and nothing ships it yet.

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

This is a workspace of its own, so its crates stay out of the main `Cargo.lock`. No CI job
builds it.

Not done: installer, updates, signing, system notifications, a remembered window size, and
opening an attached image at full size. Linux and macOS are not tried; before that, a
signal such as Ctrl+C must stop the agents there, as in `orchestra ui` (on Windows they
end with the app).
