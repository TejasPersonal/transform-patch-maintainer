# transform-patch-maintainer

A small Rust library for persistent, restorable file patches. It reconciles a transform function against a saved original snapshot, a snapshot of the last transformed output, and any external edits made to the target file, using atomic file writes via [`atomic-write-file`](https://crates.io/crates/atomic-write-file).

## How it works

A `Patcher` tracks three paths:

- **`target`**: the file you want to keep patched.
- **`snapshot`**: the original, unpatched contents of `target`.
- **`modified_snapshot`**: the last contents written by the transform.

When `Patcher::sync` runs:

1. It reads `target` and `modified_snapshot` (a missing `modified_snapshot` is treated as unpatched).
2. **No `modified_snapshot`, or `target` differs from `modified_snapshot`** (first run, or `target` was edited externally):
   - Passes `target` to your transform function.
   - `Transform::Update(new)` writes `target` to `snapshot`, writes `new` to `modified_snapshot`, and writes `new` to `target`.
   - `Transform::Restore` or `Transform::Synced` discards both snapshots (ignoring missing files).
3. **`target` matches `modified_snapshot`** (no external edits since the last sync):
   - Reads `snapshot` and passes it to your transform function.
   - `Transform::Update(new)` (when `new != target`) writes `snapshot` to `target`, updates `modified_snapshot` to `new`, and writes `new` to `target`.
   - `Transform::Restore` writes `snapshot` back to `target` and discards both snapshots.
   - `Transform::Synced` (or `Transform::Update(new)` when `new == target`) leaves all files unchanged.

All writes go through `AtomicWriteFile` (`write_all` + `commit`).

## Installation

```sh
cargo add transform-patch-maintainer
```

Requires Rust **1.85+** (edition **2024**).

## Usage

```rust
use std::convert::Infallible;
use transform_patch_maintainer::{Patcher, Transform};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let patcher = Patcher::new(
        "config.toml",
        ".state/config.toml.orig",
        ".state/config.toml.patched",
    );

    // Apply or reconcile a transform against the current file state.
    patcher.sync(|input| -> Result<Transform<Vec<u8>>, Infallible> {
        let text = String::from_utf8_lossy(input);
        if text.contains("enabled = false") {
            let updated = text.replace("enabled = false", "enabled = true");
            Ok(Transform::Update(updated.into_bytes()))
        } else {
            Ok(Transform::Synced)
        }
    })?;

    Ok(())
}
```

### Restoring

To revert `target` back to `snapshot` and remove both snapshot files:

```rust
patcher.restore()?;
```

### Other operations

- `patcher.restore()`: reads `snapshot`, writes it atomically to `target`, and removes both snapshot files.
- `patcher.discard_snapshots()`: removes `modified_snapshot` and `snapshot` without touching `target` (missing files are ignored).

### Error handling

- `Patcher::sync` returns `Result<(), SyncError<E>>`, where `SyncError<E>` is either:
  - `SyncError::Io(IoError)` — includes `operation` (`IoOperation::Read`, `Write`, or `Remove`), `file` (`ErrorFile { kind: ErrorFileKind, path: PathBuf }`), and `source: std::io::Error`.
  - `SyncError::Transform(E)` — wraps the error returned by your transform closure.
- `Patcher::restore` and `Patcher::discard_snapshots` return `Result<(), IoError>`.

## Authorship

The library code was written by a human. Only this README and the code comments were written by AI.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.
