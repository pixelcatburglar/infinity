//! Runtime custody primitives used by closed contract business.
//! The server implementation forwards the original inventory locks, split and notification paths.
use infinity_storage::{Executor, dao::items::{loading::Item, parent_locks::{LockedItems, LockRequest}}};
use infinity_service::{call::CallError, outbox::Notifications};
use crate::wallets::WalletEvents;
use infinity_sde::Sde;
use std::{future::Future, sync::Arc};

pub trait ContractRuntime: Sync {
    type Outbox: Default + Notifications + WalletEvents;
    fn dispatch<T>(&self, value: T, outbox: Self::Outbox) -> Result<T, CallError>;
    fn lock_items<'tx, X: Executor + ?Sized>(ex: &'tx X, sde: &Sde, requests: &[LockRequest], optional: &[i64]) -> impl Future<Output = Result<LockedItems<'tx>, CallError>> + Send;
    fn ensure_mutable<X: Executor + ?Sized>(ex: &X, sde: &Sde, locks: &LockedItems<'_>, ids: &[i64]) -> impl Future<Output = Result<(), CallError>> + Send;
    fn split_stack<X: Executor + ?Sized>(ex: &X, sde: &Sde, locks: Option<&LockedItems<'_>>, item: &Item, quantity: i64, owner: i64, location: i64, flag: i32, singleton: bool) -> impl Future<Output = Result<i64, CallError>> + Send;
}

/// Borrowed runtime resources; all business state remains in the original transaction/outbox.
pub struct Context<'a, C, R: ContractRuntime> {
    pub db: &'a C,
    pub sde: &'a Arc<Sde>,
    pub session: &'a infinity_core::session::Session,
    pub runtime: &'a R,
}
