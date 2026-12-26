//! Error type returned by [`crate::Patcher::sync`].

use super::io;

/// Error returned when synchronizing a patch fails.
#[derive(Debug, thiserror::Error)]
pub enum Error<E> {
    /// A filesystem read, write, or remove operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The user-supplied transform closure returned an error.
    #[error(transparent)]
    Transform(E),
}
