//! Corporation item lock queries for `itemLocking` (itemLocking.py).
//! Read-only views over `game.corp_item_locks` filtered by the caller's current
//! database corporation; pending vote-case reservations and other corporations'
//! locks are never reported. The client caches both answers and mutates the set on
//! OnLockedItemChange, so only enacted locks appear here.

use super::*;
use infinity_storage::dao::items::{corporation_locks, loading::ItemQuery};
use infinity_service::items::load_items;

fn invalid() -> CallError { notify_error(messages::corporations::INVALID_CORPORATION_ARGUMENTS) }

/// itemLocking.py: the corporation's enacted locks at one location, keyed by item.
async fn items_by_location(db: &(impl Executor + ?Sized), sde: &Sde, corporation: i64, location: i64) -> CallResult {
    let mut entries = Vec::new();
    if is_player_corp(corporation) {
        let locks = corporation_locks::list(db, corporation, location).await.map_err(db_err)?;
        let ids: Vec<i64> = locks.iter().map(|lock| lock.item_id).collect();
        if !ids.is_empty() {
            for item in load_items(db, sde, ItemQuery::Ids(&ids)).await.map_err(db_err)? {
                entries.push((Value::Int(item.item_id), infinity_service::items::item_row(&item)));
            }
        }
    }
    Ok(Value::Dict(entries))
}

/// itemLocking.py: the mutable `set` of stations holding the corporation's locks.
async fn locked_locations(db: &(impl Executor + ?Sized), corporation: i64) -> CallResult {
    let stations = if is_player_corp(corporation) {
        corporation_locks::locations(db, corporation).await.map_err(db_err)?
    } else {
        Vec::new()
    };
    Ok(Value::reduce("__builtin__.set", vec![Value::list(stations.into_iter().map(Value::Int))], None))
}

pub async fn handle(db: &(impl Executor + ?Sized), sde: &Sde, actor: i64, call: &Call<'_>) -> CallResult {
    let (corporation, _) = membership(db, actor).await?;
    match call.method {
        "GetItemsByLocation" => {
            let location = match call.args {
                [Value::Int(location)] => *location,
                _ => return Err(invalid()),
            };
            items_by_location(db, sde, corporation, location).await
        }
        "GetLockedItemLocations" => {
            if !call.args.is_empty() { return Err(invalid()); }
            locked_locations(db, corporation).await
        }
        _ => Err(invalid()),
    }
}

