//! Runtime fit evaluation and custody locks used by station repairs.
//! Paid quote and settlement rules stay here; implementations use the real
//! host fit and custody authority, never copied state.
use std::{future::Future, sync::Arc};
use infinity_service::call::CallError;
use infinity_storage::{Executor, dao::items::parent_locks::{LockedItems, LockRequest}};
use infinity_sde::Sde;
pub trait RepairFit: Send {
    fn value(&self, key: infinity_dogma::Key, attribute: i32) -> f64;
}
pub trait RepairRuntime: super::runtime::CharacterRuntime {
    type Fit: RepairFit;
    fn load_fit(ex: &(impl Executor + ?Sized), sde: Arc<Sde>, owner: i64, ship: i64) -> impl Future<Output = Result<Self::Fit, CallError>> + Send;
    fn lock_items<'a>(ex: &'a (impl Executor + ?Sized), sde: &Sde, requests: &[LockRequest]) -> impl Future<Output = Result<LockedItems<'a>, CallError>> + Send;
}
