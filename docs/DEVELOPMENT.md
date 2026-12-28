# Building and testing

## Build

You need [Rust](https://rustup.rs) and a C compiler (on Windows, the Visual Studio Build Tools). From a
copy of this repository:

```bash
cargo install --locked --path crates/orchestra     # puts `orchestra` on your PATH
cargo build --release --locked                     # or only builds target/release/orchestra
```

| Folder | What is in it |
|---|---|
| `crates/orchestra` | The program: agents, sessions, local server, command line |
| `crates/orchestra-platform` | What differs between Windows, Linux and macOS: processes, locks, keys |
| `web/` | The page (React, TypeScript). Its built form in `web/dist` goes into the program |
| `desktop/` | A window of its own, made with Tauri, and its Windows installer |
| `docs/rust/` | Records of the move from Go to Rust |

## Test

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

On Linux, the whole program is also tested from outside, with signals and on a terminal (Python's standard library only):

```bash
cargo build --locked
ORCHESTRA_PROGRAM=target/debug/orchestra python3 -m unittest tests/program/test_program.py
```

The UI (React, in `web/`) builds into `web/dist`, which the program embeds:

```bash
cd web
npm ci
npm run build
npm test                 # unit tests
npx playwright test      # browser tests against a server with a made-up agent
                         # (crates/orchestra/examples/ui_fixture.rs), or the
                         # program that ORCHESTRA_E2E_FIXTURE names
```

## Checks on GitHub

**CI** (`.github/workflows/ci.yml`) runs all of this on every pull request and on `main`,
except when only documents change:

- the Rust checks and tests on Windows and Linux, and on Linux the whole program from outside. macOS is only checked from Linux and built, as GitHub's macOS runners kept cancelling jobs
- a made-up key saved, read and deleted in the real keyring of Windows and Linux
- the UI unit tests and build on Linux, and a check that the committed `web/dist` matches the source (rebuild and commit it when the UI changes)
- the browser tests on Windows with Microsoft Edge; failure screenshots are uploaded as an artifact

Tests use throwaway repositories, recorded real CLI output and fake agents; they never use real API credentials or credits.

## Release

1. Start the workflow "Release packages" (Actions, Run workflow) on `main` with a version such as
   `v1.2.3`. It builds Orchestra for Windows, Linux and macOS, starts each package on its own system
   when GitHub has one free, and does the same with the Windows installer. It keeps them with the
   licenses of what is inside and a `SHA256SUMS` file for 30 days. It publishes nothing.
2. Try the package for your system.
3. Publish all the files as a GitHub release.

For this computer's system only: `.github/scripts/package.sh v1.2.3 <Rust target>`, which writes to
`dist-release/`. If the page changed, run `npm run build` in `web/` first.
