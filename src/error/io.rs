//! Structured I/O error types with operation and file-role context.

use std::{io, path::PathBuf};

/// The filesystem operation that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Operation {
    /// Failed while reading a file.
    #[error("reading")]
    Read,
    /// Failed while atomically writing a file.
    #[error("writing")]
    Write,
    /// Failed while removing a file.
    #[error("removing")]
    Remove,
}

/// Identifies which of the three managed files an I/O error occurred on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FileKind {
    /// The live target file being patched or restored.
    #[error("target")]
    Target,
    /// The saved original (unpatched) baseline snapshot file.
    #[error("snapshot")]
    Snapshot,
    /// The saved last-patched snapshot file used for change detection.
    #[error("modified snapshot")]
    ModifiedSnapshot,
}

/// Describes the role and path of a file involved in an [`Error`].
#[derive(Debug, thiserror::Error)]
#[error("{kind} file `{}`", path.display())]
pub struct File {
    /// Role of the file within the patcher.
    pub kind: FileKind,
    /// Filesystem path of the file.
    pub path: PathBuf,
}

/// An I/O error enriched with the failed [`Operation`] and target [`File`].
#[derive(Debug, thiserror::Error)]
#[error("failed {operation} {file}")]
pub struct Error {
    /// The operation that failed.
    pub operation: Operation,
    /// Metadata identifying the file involved.
    pub file: File,
    /// Underlying standard library I/O error.
    pub source: io::Error,
}

impl Error {
    /// Constructs a new contextual I/O error.
    pub fn new(
        operation: Operation,
        kind: FileKind,
        path: impl Into<PathBuf>,
        source: io::Error,
    ) -> Self {
        Self {
            operation,
            file: File {
                kind,
                path: path.into(),
            },
            source,
        }
    }
}

/// Extension trait for [`io::Result<()>`] helpers used internally.
pub(crate) trait ResultExtension {
    /// Converts [`io::ErrorKind::NotFound`] into `Ok(())`, preserving all other
    /// errors.
    fn ok_not_found(self) -> io::Result<()>;
}

impl ResultExtension for io::Result<()> {
    fn ok_not_found(self) -> io::Result<()> {
        match self {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}
