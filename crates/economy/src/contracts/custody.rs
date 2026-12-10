//! Contract item custody for contractProxy, mirroring
//! `eve/client/script/ui/shared/neocom/contracts/contracts.py` and contract details.
//! Uses `game.contracts` and `game.items` through shared inventory and transfer APIs.
//! Corporate receipts use station Deliveries; as a server policy, requested corporate
//! exchange items also come from Deliveries. A lost source office falls back to Deliveries.
//! Transactions and courier package authorization remain with lifecycle callers; structures
//! are not supported.
//! Corporation-locked and vote-reserved blueprint originals are refused inside
//! the prepared write set, covering every hand-over and escrow destruction.
//! Every final owner change screens bound descendants, loaded charges and pending reloads.

use infinity_core::consts::{FLAG_CORP_DELIVERIES, FLAG_CORP_SAG1, FLAG_HANGAR, IX_FLAG, IX_LOCATION_ID, IX_OWNER_ID};
use infinity_storage::dao::{contracts::Contract, items::{inventory as item_inventory, loading::{Item, ItemQuery}, quantities::{self, QuantityChange}, transfers}};
use infinity_storage::Executor;
use super::runtime::ContractRuntime;
use infinity_service::{corporation, inventory, items::{load_items, notify_owner_item_change, notify_owner_item_removed}};
use infinity_core::messages;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use marshal::Value;
use std::collections::BTreeMap;

pub struct Preparation<'tx> {
    pub locks: infinity_storage::dao::items::parent_locks::LockedItems<'tx>,
    pub closure: Vec<i64>,
}

pub async fn prepare<'tx, R: ContractRuntime>(
    ex: &'tx (impl Executor + ?Sized), sde: &Sde, roots: &[i64], extra: &[i64],
) -> Result<Preparation<'tx>, CallError> {
    use infinity_storage::dao::items::{deliveries, parent_locks::{self, LockRequest, LockStrength}};
    let closure = item_inventory::descendants(ex, roots).await.map_err(db_err)?;
    let mut writes = closure.clone();
    writes.extend_from_slice(extra);
    writes.sort_unstable();
    writes.dedup();
    let captured = parent_locks::capture(ex, &writes).await.map_err(db_err)?;
    let lineage = deliveries::ancestry_many(ex, &writes).await.map_err(db_err)?;
    let mut requests: Vec<_> = writes.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
    requests.extend(lineage.iter().filter(|row| writes.binary_search(&row.ancestor.item_id).is_err()).map(|row| LockRequest {
        item_id: row.ancestor.item_id,
        strength: if sde.types.get(row.ancestor.type_id).is_some_and(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP)) {
            LockStrength::Update
        } else { LockStrength::Share },
    }));
    let locks = R::lock_items(ex, sde, &requests, &[]).await?;
    let stale = || notify_error(messages::CONTRACT_ITEM_MISSING);
    if roots.iter().any(|id| closure.binary_search(id).is_err()) || captured.len() != writes.len()
        || captured.iter().any(|old| !locks.row(old.item_id).is_some_and(|row| row.same_metadata(old)))
        || item_inventory::descendants(ex, roots).await.map_err(db_err)? != closure
        || deliveries::ancestry_many(ex, &writes).await.map_err(db_err)? != lineage {
        return Err(stale());
    }
    // Enacted corporation locks and pending vote-case reservations freeze blueprint
    // originals anywhere in the prepared write set, which covers every closure
    // handed over or destroyed by the lifecycle callers.
    R::ensure_mutable(ex, sde, &locks, &writes).await?;
    Ok(Preparation { locks, closure })
}

#[derive(Clone, Copy)]
pub struct Custody { pub owner: i64, pub location: i64, pub flag: i32 }

pub async fn issuer_source(ex: &(impl Executor + ?Sized), actor: i64, corp: i64, for_corp: bool, station: i64, requested_flag: i32) -> Result<Custody, CallError> {
    if !for_corp { return Ok(Custody { owner: actor, location: station, flag: FLAG_HANGAR }); }
    let flag = if requested_flag == FLAG_HANGAR { FLAG_CORP_SAG1 } else { requested_flag };
    if !corporation::is_player_corp(corp) || !inventory::may_take_corp_hangar(ex, actor, corp, station, flag).await? {
        return Err(notify_error(messages::NO_CORPORATION_HANGAR_TAKE_ROLE));
    }
    let location = if flag == FLAG_CORP_DELIVERIES { station } else {
        inventory::office_at(ex, corp, station).await?.ok_or_else(|| notify_error(messages::NOT_YOUR_CORPORATION_HANGAR))?
    };
    Ok(Custody { owner: corp, location, flag })
}

pub fn receiving(owner: i64, station: i64) -> Custody {
    Custody { owner, location: station, flag: if corporation::is_player_corp(owner) { FLAG_CORP_DELIVERIES } else { FLAG_HANGAR } }
}

pub async fn issuer_return(ex: &(impl Executor + ?Sized), contract: &Contract) -> Result<Custody, CallError> {
    if !contract.for_corp { return Ok(receiving(contract.issuer, contract.start)); }
    if (contract.issuer_hangar_flag == FLAG_CORP_DELIVERIES && contract.issuer_source_location == contract.start)
        || ((FLAG_CORP_SAG1..FLAG_CORP_SAG1 + infinity_core::consts::CORP_HANGAR_DIVISIONS).contains(&contract.issuer_hangar_flag)
            && inventory::office_at(ex, contract.issuer_corp, contract.start).await? == Some(contract.issuer_source_location)) {
        return Ok(Custody { owner: contract.issuer_corp, location: contract.issuer_source_location, flag: contract.issuer_hangar_flag });
    }
    Ok(receiving(contract.issuer_corp, contract.start))
}

pub async fn hand_over<R: ContractRuntime>(ex: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut R::Outbox, roots: &[i64], destination: Custody, old_location: i64, preparation: &Preparation<'_>, created: &[i64]) -> Result<(), CallError> {
    let closure = item_inventory::descendants(ex, roots).await.map_err(db_err)?;
    if roots.iter().any(|id| closure.binary_search(id).is_err())
        || created.iter().any(|id| !roots.contains(id))
        || closure.iter().any(|id| preparation.closure.binary_search(id).is_err() && !created.contains(id)) {
        return Err(notify_error(messages::CONTRACT_ITEM_MISSING));
    }
    if !infinity_service::soul_bound::transfer_allowed(ex, roots, destination.owner).await? {
        return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
    }
    let old = load_items(ex, sde, ItemQuery::Ids(roots)).await.map_err(db_err)?;
    if old.len() != roots.len() || old.iter().any(|item| item.location_id != old_location) { return Err(notify_error(messages::CONTRACT_ITEM_MISSING)); }
    let contents = load_items(ex, sde, ItemQuery::Ids(&closure)).await.map_err(db_err)?;
    if contents.len() != closure.len() || contents.iter().any(|item| item.owner_id != destination.owner && !sde.is_tradable(item.type_id)) {
        return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
    }
    for item in &old {
        if corporation::is_player_corp(item.owner_id) && item.location_id >= 0 {
            infinity_service::items::notify_corp_item_removed(ex, outbox, item).await?;
        }
        if !item_inventory::move_item(ex, item, destination.location, destination.flag, destination.owner, item.singleton).await.map_err(db_err)? {
            return Err(notify_error(messages::CONTRACT_ITEM_MISSING));
        }
    }
    let plan: Vec<_> = old.iter().map(|item| transfers::Transfer { item_id: item.item_id, owner: destination.owner, location: destination.location, flag: destination.flag }).collect();
    if !transfers::hand_over(ex, &plan, &closure, &preparation.locks, created).await.map_err(db_err)? {
        return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
    }
    let docked = if corporation::is_player_corp(destination.owner) { false } else { transfers::docked(ex, destination.owner).await.map_err(db_err)? == Some(destination.location) };
    for item in load_items(ex, sde, ItemQuery::Ids(roots)).await.map_err(db_err)? {
        let previous = old.iter().find(|old| old.item_id == item.item_id).ok_or_else(|| notify_error(messages::CONTRACT_ITEM_MISSING))?;
        let change = vec![(IX_LOCATION_ID, Value::Int(previous.location_id)), (IX_OWNER_ID, Value::Int(previous.owner_id)), (IX_FLAG, Value::Int(i64::from(previous.flag_id)))];
        if !corporation::is_player_corp(previous.owner_id) && (previous.owner_id != destination.owner || !docked) && previous.location_id >= 0 {
            notify_owner_item_change(outbox, &item, previous.owner_id, change.iter().cloned());
        }
        if corporation::is_player_corp(destination.owner) {
            infinity_service::items::notify_corp_item_change(ex, outbox, &item, change).await?;
        } else if docked {
            notify_owner_item_change(outbox, &item, destination.owner, change);
        }
    }
    Ok(())
}

pub async fn remove_package<R: ContractRuntime>(ex: &(impl Executor + ?Sized), outbox: &mut R::Outbox, item: &Item) -> Result<(), CallError> {
    if corporation::is_player_corp(item.owner_id) {
        infinity_service::items::notify_corp_item_removed(ex, outbox, item).await?;
    } else {
        notify_owner_item_removed(outbox, item.clone(), item.owner_id);
    }
    let changes = BTreeMap::from([(item.item_id, QuantityChange::new(item, None))]);
    if !quantities::apply(ex, &changes).await.map_err(db_err)? { return Err(notify_error(messages::CONTRACT_ITEM_MISSING)); }
    Ok(())
}


