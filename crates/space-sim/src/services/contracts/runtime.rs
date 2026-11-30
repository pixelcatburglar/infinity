//! Production contract inventory and World dispatch adapter.
//! Uses the same parent locks, corporation freeze rules and inventory notifications as other services.
use infinity_economy::contracts::runtime::{Context, ContractRuntime};
use infinity_service::call::CallError;
use infinity_storage::{Executor, dao::items::{loading::Item, parent_locks::{LockedItems, LockRequest}}};
use infinity_sde::Sde;
use crate::{client::Client, db::{Db, outbox::{dispatch_world, Outbox}}, services::inventory, space::World};
use std::future::Future;

impl ContractRuntime for World {
    type Outbox = Outbox;
    fn dispatch<T>(&self, value: T, outbox: Outbox) -> Result<T, CallError> { dispatch_world(value, outbox, self) }
    fn lock_items<'tx, X: Executor + ?Sized>(ex: &'tx X, sde: &Sde, requests: &[LockRequest], optional: &[i64]) -> impl Future<Output = Result<LockedItems<'tx>, CallError>> + Send {
        infinity_service::items::custody::lock_items(ex, sde, requests, optional)
    }
    fn ensure_mutable<X: Executor + ?Sized>(ex: &X, sde: &Sde, locks: &LockedItems<'_>, ids: &[i64]) -> impl Future<Output = Result<(), CallError>> + Send {
        async move {
            let blueprints = infinity_social::corps::item_locks::locked_blueprints(sde, locks, ids)?;
            infinity_social::corps::item_locks::ensure_mutable(ex, &blueprints).await
        }
    }
    fn split_stack<X: Executor + ?Sized>(ex: &X, sde: &Sde, locks: Option<&LockedItems<'_>>, item: &Item, quantity: i64, owner: i64, location: i64, flag: i32, singleton: bool) -> impl Future<Output = Result<i64, CallError>> + Send {
        inventory::stacks::split_stack(ex, sde, locks, item, quantity, owner, location, flag, singleton)
    }
}
pub(super) fn context(c: &Client) -> Context<'_, Db, World> {
    Context { db: &c.db, sde: &c.sde, session: &c.session, runtime: &c.world }
}
