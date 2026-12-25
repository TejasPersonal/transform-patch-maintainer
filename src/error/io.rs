use std::{io, path::PathBuf};

/// Filesystem operation that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Operation {
    #[error("reading")]
    Read,
    #[error("writing")]
    Write,
    #[error("removing")]
    Remove,
}

/// Role of the file involved in an [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FileKind {
    #[error("target")]
    Target,
    #[error("snapshot")]
    Snapshot,
    #[error("modified snapshot")]
    ModifiedSnapshot,
}

/// Identifies the file on which an [`Error`] occurred.
#[derive(Debug, thiserror::Error)]
#[error("{kind} file `{}`", path.display())]
pub struct File {
    pub kind: FileKind,
    pub path: PathBuf,
}

/// I/O error annotated with the failing operation and target file role.
#[derive(Debug, thiserror::Error)]
#[error("failed {operation} {file}")]
pub struct Error {
    pub operation: Operation,
    pub file: File,
    pub source: io::Error,
}

impl Error {
    /// Creates a new [`Error`] for the given operation, file kind, path, and source error.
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

pub(crate) trait ResultExtension {
    /// Converts `io::ErrorKind::NotFound` into `Ok(())`.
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
