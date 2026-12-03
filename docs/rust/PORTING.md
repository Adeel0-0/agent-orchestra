# Differences between Go and Rust

Rust copies Go's behavior exactly. Every difference must be listed here, with the
owner's approval and the test that shows it's safe. If something isn't listed, Rust
must match Go.

| Area | Go | Rust | Approved | How it's checked |
|---|---|---|---|---|
| Windows lock range (`writer.lock.guard` and `server.lock`) | `LockFileEx` on byte 0 only | Standard-library `File::lock`/`try_lock`, which use `LockFileEx` on the whole file | Owner, 2026-12-03 (PR 1A: standard library, no new crates, no unsafe code) | The two ranges overlap, so each language waits for the other. `tests/parity/locks_test.go` runs Go against Rust in both directions, and Rust against Rust, on Windows, Linux and macOS in CI. While Rust holds a lock, other programs also can't read or write **any** part of that file. Go only reads and writes byte 0 of `server.lock`, and the guard file is empty, so nothing is affected today |
| Windows guard lock retries | Retries on `ERROR_LOCK_VIOLATION` and `ERROR_IO_PENDING` | Retries on `ERROR_LOCK_VIOLATION` only (the standard library's "would block") | Owner, 2026-12-03 | `ERROR_IO_PENDING` only happens with asynchronous file handles. Both versions open these files synchronously, so it can't happen |
| OS error text on Linux and macOS | Go's own lowercase messages, such as `no such file or directory` | The system's messages, such as `No such file or directory` | Owner, 2026-12-03, for now: match Go's wording when the Rust CLI prints these errors (Phase 2) | Rust uses Go's error structure (`mkdir <folder>: …`, `open <file>: …`, `locking <file>: …`, `unlocking <file>: …`, with absolute paths for the guard lock) and removes Rust's ` (os error N)`. On Windows both use the Windows message, so they match. No test compares this text yet. The comparison suite will when the Rust CLI arrives |
| Which folder a failed `mkdir` names | Go's `MkdirAll` names the first folder it couldn't create, which may be a parent | Rust names the `.orchestra` folder it was asked to create | Owner, 2026-12-03 | Only the message differs: both fail in the same cases |

The approval for this difference also says: **if any test shows a gap, stop and ask
about `windows-sys` or `rustix`, and copy Go's byte-0 lock exactly.**
