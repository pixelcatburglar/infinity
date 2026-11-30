//! Managed transaction callback contracts and PostgreSQL conflict classification.
//! Callers supply the real transaction runner and effects; this module owns no pool or queue.

use std::{future::Future, pin::Pin};
use tokio_postgres::error::SqlState;
use crate::{Error, Executor};

pub type TxFuture<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

pub trait TransactionError: From<Error> {
    fn is_retryable_transaction(&self) -> bool;
}

pub fn retryable_sqlstate(code: Option<&SqlState>) -> bool {
    code.is_some_and(|code| *code == SqlState::T_R_DEADLOCK_DETECTED || *code == SqlState::T_R_SERIALIZATION_FAILURE)
}

pub fn retryable_postgres(error: &tokio_postgres::Error) -> bool {
    retryable_sqlstate(error.code())
}

impl TransactionError for Error {
    fn is_retryable_transaction(&self) -> bool {
        match self {
            Error::Postgres(error) => retryable_postgres(error),
            Error::Pool(_) | Error::Progress(_) | Error::InvalidItemLockRequest(_) => false,
            #[cfg(feature = "test-faults")]
            Error::CommitResultLost => false,
            Error::StaleSnapshot(_) => true,
        }
    }
}

pub trait TransactionContext<O: Default + Send>: Executor {
    type Tx<'tx>: Executor + 'tx;

    #[track_caller]
    fn transaction<'s, T, R, E, F, D, DFut>(
        &'s self, operation: F, dispatch: D,
    ) -> impl Future<Output = Result<R, E>> + Send
    where
        T: Send,
        R: Send,
        E: TransactionError + Send,
        F: for<'call, 'tx> FnMut(&'call Self::Tx<'tx>, &'call mut O) -> TxFuture<'call, T, E> + Send,
        D: FnOnce(T, O) -> DFut + Send,
        DFut: Future<Output = Result<R, E>> + Send;
}

#[cfg(test)]
mod tests;
