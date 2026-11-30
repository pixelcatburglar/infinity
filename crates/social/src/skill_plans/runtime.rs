//! Runtime capabilities for committed skill-plan notices and real skill expiry.
//! Implemented by the database, outbox and live world; no business state is copied here.
use std::{future::Future, sync::Arc};
use infinity_sde::Sde;
use infinity_service::call::CallError;
use infinity_storage::transaction::TransactionContext;

pub trait PlanOutbox: Default + Send {
    type Notice: Send + Sync;
    fn notify_gateway(&mut self, notice: Self::Notice);
}

pub trait PlanDatabase: TransactionContext<Self::Outbox> {
    type Outbox: PlanOutbox;
    fn wake_recovery();
}

pub trait PlanRuntime: Sync {
    type Database: PlanDatabase;
    type PublicationGuard: Send;
    fn corporation_publication(&self, corporation: i64) -> impl Future<Output = Self::PublicationGuard> + Send;
    fn dispatch<T>(&self, value: T, outbox: <Self::Database as PlanDatabase>::Outbox) -> Result<T, CallError>;
    fn advance_expired(&self, db: &Self::Database, character: i64, now: i64) -> impl Future<Output = Result<(), CallError>> + Send;
    fn sde(&self) -> &Arc<Sde>;
}
