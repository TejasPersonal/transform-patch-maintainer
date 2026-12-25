use super::io;

/// Error returned by [`crate::Patcher::sync`].
#[derive(Debug, thiserror::Error)]
pub enum Error<E> {
    /// A filesystem operation failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The transform callback returned an error.
    #[error(transparent)]
    Transform(E),
}
