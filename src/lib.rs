//! Restorable file patch maintainer that reconciles transforms against
//! snapshots and external edits using atomic writes.
//!
//! [`Patcher`] manages three files:
//! - **target**: the live file being patched or restored.
//! - **snapshot**: the original, unpatched baseline content.
//! - **modified snapshot**: the last patched content written by [`Patcher::sync`].
//!
//! When [`Patcher::sync`] runs, it compares the live target file against the
//! recorded modified snapshot (unless told explicitly via [`LiveState`]) to
//! decide whether the transform should see the live file as the new baseline
//! (`Changed`) or the original snapshot (`Same`).

use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};

use atomic_write_file::AtomicWriteFile;

mod error;

use error::io::ResultExtension;

pub use error::io::Error as IoError;
pub use error::io::File as ErrorFile;
pub use error::io::FileKind as ErrorFileKind;
pub use error::io::Operation as IoOperation;
pub use error::sync::Error as SyncError;

/// Indicates whether the target file has been modified externally since the
/// last [`Patcher::sync`] call.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LiveState {
    /// Detect automatically by comparing the target file with the modified
    /// snapshot. If the modified snapshot is missing or differs from the
    /// target, the target is treated as [`LiveState::Changed`].
    #[default]
    Any,
    /// Treat the target file as externally modified, using its current
    /// contents as both `base` and `live` inputs to the transform.
    Changed,
    /// Treat the target file as unchanged from the last patch, using the
    /// stored snapshot as `base` and the current target as `live`.
    Same,
}

/// Byte slices passed to the transform closure during [`Patcher::sync`].
#[derive(Debug, Clone, Copy)]
pub struct Transform<'c> {
    /// Baseline content to transform from: either the live target (when
    /// treated as changed) or the saved original snapshot (when unchanged).
    pub base: &'c [u8],
    /// Current contents of the target file on disk.
    pub live: &'c [u8],
}

/// Outcome returned by a transform closure passed to [`Patcher::sync`].
#[derive(Debug)]
pub enum Transformed<C = Vec<u8>> {
    /// Replace the target file with `C` and update the snapshots accordingly.
    Update(C),
    /// Restore the target file back to the saved snapshot and delete snapshots.
    ///
    /// When the live file was treated as [`LiveState::Changed`], snapshots are
    /// simply discarded and the target file is left untouched.
    Restore,
    /// Leave the target file and snapshots as they are.
    ///
    /// When the live file was treated as [`LiveState::Changed`], snapshots are
    /// discarded because the existing snapshot no longer matches the target.
    Retain,
}

/// Atomically writes `content` to `file`, wrapping any I/O error with context.
fn write(file: &Path, kind: ErrorFileKind, content: &[u8]) -> Result<(), IoError> {
    AtomicWriteFile::open(file)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.commit()
        })
        .map_err(|error| IoError::new(IoOperation::Write, kind, file, error))
}

/// Reads the full contents of `file`, wrapping any I/O error with context.
fn read(file: &Path, kind: ErrorFileKind) -> Result<Vec<u8>, IoError> {
    fs::read(file).map_err(|error| IoError::new(IoOperation::Read, kind, file, error))
}

/// Removes `file` if it exists; ignores [`io::ErrorKind::NotFound`].
fn remove_if_exists(file: &Path, kind: ErrorFileKind) -> Result<(), IoError> {
    fs::remove_file(file)
        .ok_not_found()
        .map_err(|error| IoError::new(IoOperation::Remove, kind, file, error))
}

/// Coordinates atomic reads, writes, snapshot tracking, and restoration for a
/// single target file.
#[derive(Debug)]
pub struct Patcher {
    /// Path to the live target file.
    pub target: PathBuf,
    /// Path where the original (unpatched) baseline snapshot is stored.
    pub snapshot: PathBuf,
    /// Path where the last patched output is stored for change detection.
    pub modified_snapshot: PathBuf,
}

impl Patcher {
    /// Creates a new [`Patcher`] for the given target, snapshot, and modified
    /// snapshot paths.
    pub fn new(
        target: impl Into<PathBuf>,
        snapshot: impl Into<PathBuf>,
        modified_snapshot: impl Into<PathBuf>,
    ) -> Self {
        Self {
            target: target.into(),
            snapshot: snapshot.into(),
            modified_snapshot: modified_snapshot.into(),
        }
    }

    /// Atomically writes `content` to the target file.
    fn write_target(&self, content: impl AsRef<[u8]>) -> Result<(), IoError> {
        write(&self.target, ErrorFileKind::Target, content.as_ref())
    }

    /// Atomically writes `content` to the baseline snapshot file.
    fn write_snapshot(&self, content: &[u8]) -> Result<(), IoError> {
        write(&self.snapshot, ErrorFileKind::Snapshot, content)
    }

    /// Atomically writes `content` to the modified snapshot file.
    fn write_modified_snapshot(&self, content: impl AsRef<[u8]>) -> Result<(), IoError> {
        write(
            &self.modified_snapshot,
            ErrorFileKind::ModifiedSnapshot,
            content.as_ref(),
        )
    }

    /// Reads the current contents of the target file.
    fn read_target(&self) -> Result<Vec<u8>, IoError> {
        read(&self.target, ErrorFileKind::Target)
    }

    /// Reads the saved baseline snapshot file.
    fn read_snapshot(&self) -> Result<Vec<u8>, IoError> {
        read(&self.snapshot, ErrorFileKind::Snapshot)
    }

    /// Reads the saved modified snapshot file.
    fn read_modified_snapshot(&self) -> Result<Vec<u8>, IoError> {
        read(&self.modified_snapshot, ErrorFileKind::ModifiedSnapshot)
    }

    /// Removes the modified snapshot and baseline snapshot files if they exist.
    ///
    /// The modified snapshot is removed first so that if removing the baseline
    /// snapshot fails, the state does not appear cleanly patched on the next
    /// sync.
    pub fn discard_snapshots(&self) -> Result<(), IoError> {
        remove_if_exists(&self.modified_snapshot, ErrorFileKind::ModifiedSnapshot)?;
        remove_if_exists(&self.snapshot, ErrorFileKind::Snapshot)
    }

    /// Restores the target file from the saved baseline snapshot and removes
    /// both snapshot files.
    pub fn restore(&self) -> Result<(), IoError> {
        self.write_target(self.read_snapshot()?)?;
        self.discard_snapshots()
    }

    /// Applies `transform` to the target file while reconciling it against the
    /// stored snapshots and `live_state`.
    ///
    /// # Behavior by resolved state
    ///
    /// - **`LiveState::Changed`** (or `Any` when the modified snapshot is
    ///   missing or differs from the target):
    ///   - Passes `Transform { base: &target, live: &target }` to `transform`.
    ///   - On `Transformed::Update(new)`, records the current target as
    ///     `snapshot`, writes `new` to `modified_snapshot`, and atomically
    ///     writes `new` to `target`.
    ///   - On `Transformed::Restore` or `Transformed::Retain`, discards both
    ///     snapshot files and leaves `target` untouched.
    /// - **`LiveState::Same`** (or `Any` when the modified snapshot matches
    ///   the target):
    ///   - Reads `snapshot` and passes `Transform { base: &snapshot, live: &target }`.
    ///   - On `Transformed::Update(new)`, writes `snapshot` to `target`,
    ///     updates `modified_snapshot` to `new`, and writes `new` to `target`.
    ///   - On `Transformed::Restore`, writes `snapshot` to `target` and
    ///     discards both snapshot files.
    ///   - On `Transformed::Retain`, does nothing.
    pub fn sync<F, C, E>(&self, transform: F, live_state: LiveState) -> Result<(), SyncError<E>>
    where
        F: FnOnce(Transform<'_>) -> Result<Transformed<C>, E>,
        C: AsRef<[u8]>,
        E: std::error::Error,
    {
        let target = self.read_target()?;

        // Determine whether the target has diverged from our last patched write.
        let live_state = match live_state {
            LiveState::Any => match self.read_modified_snapshot() {
                Ok(content) if content == target => LiveState::Any,
                Ok(_) => LiveState::Changed,
                Err(error) if error.source.kind() == io::ErrorKind::NotFound => LiveState::Changed,
                Err(error) => return Err(error.into()),
            },
            known => known,
        };

        // Branch 1: Target changed externally (or no prior patch exists).
        if live_state == LiveState::Changed {
            let input = Transform {
                base: &target,
                live: &target,
            };

            let Transformed::Update(new) = transform(input).map_err(SyncError::Transform)? else {
                return Ok(self.discard_snapshots()?);
            };

            // Save original baseline first, then modified snapshot, then target.
            self.write_snapshot(&target)?;
            self.write_modified_snapshot(&new)?;
            self.write_target(new)?;
            return Ok(());
        }

        // Branch 2: Target matches the last patch; reconcile against the snapshot.
        let snapshot = self.read_snapshot()?;
        let input = Transform {
            base: &snapshot,
            live: &target,
        };

        match transform(input).map_err(SyncError::Transform)? {
            Transformed::Update(new) => {
                // Restore target to snapshot first before updating modified_snapshot
                // and writing the new patched content.
                self.write_target(&snapshot)?;
                self.write_modified_snapshot(&new)?;
                self.write_target(new)?;
            }
            Transformed::Restore => {
                self.write_target(&snapshot)?;
                self.discard_snapshots()?;
            }
            Transformed::Retain => {}
        }

        Ok(())
    }
}
