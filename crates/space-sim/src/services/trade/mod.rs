//! Direct player trades in station hangars, mirroring `pvptradesvc.py` and
//! `pvptradewnd.py`. Durable state is stored in `game.trades` and
//! `game.trade_items`; the in-memory index is a post-commit cache only.
//! Corporation items, fitted modules and charges are not supported. Vault PLEX
//! becomes physical escrow; idle trades use the existing durable cancellation job.
mod session;
mod settle;
mod trade_mgr;
mod timeout;
mod plex;
#[cfg(all(test, any(feature = "tests-inventory", feature = "tests-economy")))]
#[path = "tests/withdrawal_capture.rs"]
pub(crate) mod withdrawal_capture;

use std::{collections::HashMap, sync::{Mutex, OnceLock}};
use {crate::{client::Client, db::outbox::{Effect, Outbox}, space::World}, infinity_storage::dao::trades::Trade}; use infinity_service::call::{Call, CallError, CallResult};

static STATE: OnceLock<Mutex<HashMap<i64, Trade>>> = OnceLock::new();
fn state() -> &'static Mutex<HashMap<i64, Trade>> { STATE.get_or_init(|| Mutex::new(HashMap::new())) }

pub(crate) fn is_trade_container(id: i64) -> bool { infinity_core::poison::lock_or_exit(state().lock()).contains_key(&id) }

pub(crate) enum TradeEffect { Put(Trade), Remove(i64), WakeScheduler }
crate::progress::leaf_effect!(TradeEffect);

pub(crate) fn dispatch<T>(value: T, outbox: Outbox<TradeEffect>, world: &World) -> Result<T, CallError> {
    for effect in outbox.into_entries() {
        match effect {
            Effect::Notification(notification) => notification.dispatch(world, None)?,
            Effect::Operation(TradeEffect::Put(trade)) => { infinity_core::poison::lock_or_exit(state().lock()).insert(trade.id, trade); }
            Effect::Operation(TradeEffect::Remove(id)) => { infinity_core::poison::lock_or_exit(state().lock()).remove(&id); }
            Effect::Operation(TradeEffect::WakeScheduler) => crate::scheduler::wake(),
        }
    }
    Ok(value)
}

pub(super) fn timeout_registration() -> crate::scheduler::Registration { timeout::registration() }

pub(super) async fn route(c: &mut Client, call: &Call<'_>) -> CallResult {
    trade_mgr::dispatch(c, call).await
}

pub(crate) async fn withdraw_plex(c: &mut Client, call: &Call<'_>) -> CallResult {
    plex::withdraw(c, call).await
}

pub(crate) async fn abort_for_char(ex: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut Outbox<TradeEffect>, char_id: i64) -> Result<(), CallError> {
    settle::abort_for_char(ex, sde, outbox, char_id).await
}

pub(crate) async fn on_leave(identity: &infinity_service::identity::Identity, db: &crate::db::Db, world: &World, sde: &std::sync::Arc<infinity_sde::Sde>) -> Result<(), CallError> {
    if identity.char_id == 0 { return Ok(()); }
    settle::leave(db, world, sde.clone(), identity.char_id).await
}

/// The caller holds the economy lock through the subsequent departure.
pub(crate) async fn on_leave_locked(db: &crate::db::Db, world: &World, sde: &std::sync::Arc<infinity_sde::Sde>, char_id: i64) -> Result<(), CallError> {
    if char_id == 0 { return Ok(()); }
    settle::leave_locked(db, world, sde.clone(), char_id).await
}

pub async fn recover(db: &crate::db::Db, world: &World, sde: std::sync::Arc<infinity_sde::Sde>) -> Result<(), CallError> {
    settle::recover(db, world, sde).await
}

#[cfg(all(test, feature = "tests-economy"))] mod tests;
