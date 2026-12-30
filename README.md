# transform-patch-maintainer

A Rust library to apply dynamic, restorable and atomic file patches.
It reconciles a transform function against a saved original snapshot, a snapshot of the last transformed output, and any external edits made to the target file, using atomic file writes via atomic-write-file.

## Overview

`Patcher` tracks three files:

- **target**: the live file being patched or restored.
- **snapshot**: the original, unpatched baseline contents.
- **modified snapshot**: the last patched contents written by `Patcher::sync`.

When `Patcher::sync` runs, it compares the current target file against `modified_snapshot` (unless overridden via `LiveState`):

- If the target has changed externally (or no `modified_snapshot` exists), the transform receives `Transform { target, snapshot: None }` (so both `input.base()` and `input.live()` return `target`):
  - `Transformed::Update(new)` saves `target` to `snapshot`, writes `new` to `modified_snapshot`, and atomically writes `new` to `target`.
  - `Transformed::Restore` or `Transformed::Retain` discards both snapshot files and leaves `target` untouched.
- If the target matches `modified_snapshot` (or `LiveState::Same` is specified), the transform receives `Transform { target, snapshot: Some(snapshot) }` (so `input.base()` returns `snapshot` and `input.live()` returns `target`):
  - `Transformed::Update(new)` restores `target` from `snapshot`, writes `new` to `modified_snapshot`, and atomically writes `new` to `target`.
  - `Transformed::Restore` writes `snapshot` back to `target` and discards both snapshot files.
  - `Transformed::Retain` leaves all three files unchanged.

All writes go through [`atomic-write-file`](https://crates.io/crates/atomic-write-file).

## Usage

```rust
use std::convert::Infallible;
use transform_patch_maintainer::{LiveState, Patcher, Transformed};

let patcher = Patcher::new(
    "config.toml",
    ".snapshots/config.toml.base",
    ".snapshots/config.toml.modified",
);

patcher.sync(
    |input| {
        let mut updated = input.base().content.to_vec();
        updated.extend_from_slice(b"\n# patched\n");
        if updated == input.live().content {
            return Ok::<_, Infallible>(Transformed::Retain);
        }
        Ok::<_, Infallible>(Transformed::Update(updated))
    },
    LiveState::Any,
)?;
```

To revert the target file back to its original snapshot and remove both snapshot files:

```rust
patcher.restore()?;
```

## Public API

- `Patcher::new(target, snapshot, modified_snapshot)` — constructs a patcher for the three paths.
- `Patcher::sync(transform, live_state)` — runs a transform closure against the resolved baseline and live contents.
- `Patcher::restore()` — restores `target` from `snapshot` and deletes both snapshot files.
- `Patcher::discard_snapshots()` — removes `modified_snapshot` and `snapshot` if present (ignoring `NotFound`).
- `LiveState` — `Any` (default, auto-detect), `Changed`, or `Same`.
- `File<'c>` — borrowed `path` and `content` byte slice for a file passed to the transform closure.
- `Transform<'c>` — opaque input passed to the transform closure, exposing `base()` (the baseline file to transform from) and `live()` (the current target file on disk).
- `Transformed<C = Vec<u8>>` — `Update(C)`, `Restore`, or `Retain`.
- Errors: `IoError`, `ErrorFile`, `ErrorFileKind`, `IoOperation`, and `SyncError<E>`.

## License

Dual-licensed under `MIT OR Apache-2.0`.
