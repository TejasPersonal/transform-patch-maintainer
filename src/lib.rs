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

/// Outcome returned by a transform function during [`Patcher::sync`].
#[derive(Debug)]
pub enum Transform<C = Vec<u8>> {
    /// Replace the target file with the given contents and record both snapshots.
    Update(C),
    /// Restore the target file from the original snapshot (if present) and discard snapshots.
    Restore,
    /// Leave the target file unchanged; discards snapshots if the target was externally modified.
    Synced,
}

fn write(file: &Path, kind: ErrorFileKind, content: &[u8]) -> Result<(), IoError> {
    AtomicWriteFile::open(file)
        .and_then(|mut file| {
            file.write_all(content)?;
            file.commit()
        })
        .map_err(|error| IoError::new(IoOperation::Write, kind, file, error))
}

fn read(file: &Path, kind: ErrorFileKind) -> Result<Vec<u8>, IoError> {
    fs::read(file).map_err(|error| IoError::new(IoOperation::Read, kind, file, error))
}

fn remove_if_exists(file: &Path, kind: ErrorFileKind) -> Result<(), IoError> {
    fs::remove_file(file)
        .ok_not_found()
        .map_err(|error| IoError::new(IoOperation::Remove, kind, file, error))
}

/// Maintains a restorable patch on a target file using two snapshot files.
#[derive(Debug)]
pub struct Patcher {
    /// Path to the file being patched.
    pub target: PathBuf,
    /// Path storing the original, unpatched contents of `target`.
    pub snapshot: PathBuf,
    /// Path storing the last contents produced by the transform.
    pub modified_snapshot: PathBuf,
}

impl Patcher {
    /// Creates a new [`Patcher`] for the given target and snapshot paths.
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

    fn write_target(&self, content: impl AsRef<[u8]>) -> Result<(), IoError> {
        write(&self.target, ErrorFileKind::Target, content.as_ref())
    }

    fn write_snapshot(&self, content: &[u8]) -> Result<(), IoError> {
        write(&self.snapshot, ErrorFileKind::Snapshot, content)
    }

    fn write_modified_snapshot(&self, content: impl AsRef<[u8]>) -> Result<(), IoError> {
        write(
            &self.modified_snapshot,
            ErrorFileKind::ModifiedSnapshot,
            content.as_ref(),
        )
    }

    fn read_target(&self) -> Result<Vec<u8>, IoError> {
        read(&self.target, ErrorFileKind::Target)
    }

    fn read_snapshot(&self) -> Result<Vec<u8>, IoError> {
        read(&self.snapshot, ErrorFileKind::Snapshot)
    }

    fn read_modified_snapshot(&self) -> Result<Vec<u8>, IoError> {
        read(&self.modified_snapshot, ErrorFileKind::ModifiedSnapshot)
    }

    /// Removes `modified_snapshot` and `snapshot` if they exist, leaving `target` untouched.
    pub fn discard_snapshots(&self) -> Result<(), IoError> {
        remove_if_exists(&self.modified_snapshot, ErrorFileKind::ModifiedSnapshot)?;
        remove_if_exists(&self.snapshot, ErrorFileKind::Snapshot)
    }

    /// Restores `target` from `snapshot` and removes both snapshot files.
    pub fn restore(&self) -> Result<(), IoError> {
        self.write_target(self.read_snapshot()?)?;
        self.discard_snapshots()
    }

    /// Reconciles `target` against `snapshot`, `modified_snapshot`, and `transform`.
    ///
    /// - If `modified_snapshot` is missing or differs from `target`, `transform` receives the
    ///   current `target` bytes. `Update` saves the new baseline and applies the patch; `Restore`
    ///   and `Synced` discard any existing snapshots.
    /// - If `target` matches `modified_snapshot`, `transform` receives the original `snapshot`
    ///   bytes. `Update` re-applies the patch when the output changes; `Restore` reverts `target`
    ///   to `snapshot` and discards both snapshots; `Synced` (or an identical `Update`) is a no-op.
    pub fn sync<F, C, E>(&self, transform: F) -> Result<(), SyncError<E>>
    where
        F: FnOnce(&[u8]) -> Result<Transform<C>, E>,
        C: AsRef<[u8]>,
        E: std::error::Error,
    {
        let target = self.read_target()?;

        let modified = match self.read_modified_snapshot() {
            Ok(content) => Some(content),
            // Treat a missing modified snapshot as unpatched.
            Err(error) if error.source.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };

        // First run or external edit: re-baseline from the current target contents.
        if modified.as_ref() != Some(&target) {
            let Transform::Update(new) = transform(&target).map_err(SyncError::Transform)? else {
                return Ok(self.discard_snapshots()?);
            };

            self.write_snapshot(&target)?;
            self.write_modified_snapshot(&new)?;
            self.write_target(new)?;
            return Ok(());
        }

        // Target still matches our last patch: re-run transform against the original snapshot.
        let snapshot = self.read_snapshot()?;

        match transform(&snapshot).map_err(SyncError::Transform)? {
            Transform::Update(new) if new.as_ref() != target.as_slice() => {
                // Revert target to snapshot before updating modified_snapshot and applying new bytes.
                self.write_target(&snapshot)?;
                self.write_modified_snapshot(&new)?;
                self.write_target(new)?;
            }
            Transform::Restore => {
                self.write_target(&snapshot)?;
                self.discard_snapshots()?;
            }
            _ => {}
        }

        Ok(())
    }
}
