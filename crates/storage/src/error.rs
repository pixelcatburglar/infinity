//! PostgreSQL boundary errors shared by persistence and its callers.
//! Runtime policy and retries remain with the transaction owner.

#[derive(Debug)]
pub enum Error {
    Pool(deadpool_postgres::PoolError),
    Postgres(tokio_postgres::Error),
    Progress(anyhow::Error),
    InvalidItemLockRequest(&'static str),
    /// An observed pre-lock snapshot changed before the write could settle.
    StaleSnapshot(&'static str),
    /// The managed commit succeeded, but its owner did not receive the result.
    #[cfg(feature = "test-faults")]
    CommitResultLost,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Pool(e) => write!(f, "database pool: {e}"),
            Self::Progress(e) => write!(f, "progress: {e}"),
            Self::InvalidItemLockRequest(reason) => write!(f, "invalid item lock request: {reason}"),
            Self::StaleSnapshot(reason) => write!(f, "stale operation snapshot: {reason}"),
            #[cfg(feature = "test-faults")]
            Self::CommitResultLost => write!(f, "committed transaction result was lost"),
            Self::Postgres(e) => write!(f, "PostgreSQL: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Pool(e) => Some(e),
            Self::Progress(e) => Some(e.as_ref()),
            Self::InvalidItemLockRequest(_) | Self::StaleSnapshot(_) => None,
            #[cfg(feature = "test-faults")]
            Self::CommitResultLost => None,
            Self::Postgres(e) => Some(e),
        }
    }
}

impl From<deadpool_postgres::PoolError> for Error {
    fn from(error: deadpool_postgres::PoolError) -> Self { Self::Pool(error) }
}

impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self { Self::Postgres(error) }
}
