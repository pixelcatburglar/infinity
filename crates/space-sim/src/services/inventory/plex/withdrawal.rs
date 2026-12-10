//! Five-argument PLEX withdrawal to a personal NPC hangar or owned ship hold.
//! Mirrors plexVault.py; uses the unique vault writer and existing hold admission.
//! Live ship quantities settle and refresh under LoadedHolds. Corporation, shared,
//! structure and nested-container destinations are not supported.
use super::*;
use crate::services::{combat::loaded::LoadedHolds, inventory::{hold_storage::{self, Addition, CapacitySource, Replaced}, holds}};
use infinity_core::consts::{CATEGORY_SHIP, FLAG_FLEET_HANGAR};

pub(super) async fn withdraw(c: &mut Client, call: &Call<'_>) -> CallResult {
    if call.args.len() != 5 || !matches!(call.args.get(4), Some(Value::None)) { return Err(invalid()); }
    let location = infinity_service::call::value_positive_id(call.args.get(1)).ok_or_else(invalid)?;
    let amount = infinity_service::call::value_positive_id(call.args.first()).ok_or_else(|| notify_error(messages::INSUFFICIENT_ITEM_QUANTITY))?;
    let flag = infinity_service::call::value_int(call.args.get(3)).and_then(|v| i32::try_from(v).ok()).ok_or_else(invalid)?;
    let character = c.session.int("charid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let user = c.login.user_id;
    if user <= 0 { return Err(invalid()); }
    let station = c.session.int("stationid");
    let hangar = station == Some(location) && flag == FLAG_HANGAR && c.sde.map.station(location).is_some();
    if !hangar && (flag == FLAG_FLEET_HANGAR || holds::descriptor(flag).is_none() || !holds::accepts(&c.sde, flag, TYPE_PLEX)) { return Err(invalid()); }
    if !hangar && station.is_some_and(|station| c.sde.map.station(station).is_none()) { return Err(invalid()); }
    if !hangar && station.is_none() && c.session.int("shipid") != Some(location) { return Err(invalid()); }
    let ships: Vec<_> = if hangar || station.is_some() { vec![] } else {
        vec![(c.session.int("solarsystemid").ok_or_else(invalid)?, location)]
    };
    let armed = LoadedHolds::arm(&c.world, &ships, invalid()).await?;
    let _lock = infinity_economy::market::lock().await;
    let hulls: Vec<_> = ships.iter().map(|&(_, ship)| ship).collect();
    let _guards = c.world.lock_ships(&hulls).await;
    let mut loaded = LoadedHolds::lock(&c.world, armed, invalid()).await?;
    let settlement = loaded.settlement();
    let db = c.db.clone();
    let world = c.world.clone();
    let sde = c.sde.clone();
    let sender = c.notify_tx.clone();
    let audience = if c.world.is_online(character) { VaultAudience::Account } else { VaultAudience::UnpublishedCaller { character_id: Some(character) } };
    let system = c.session.int("solarsystemid");
    loaded.may_execute();
    let result = db.transaction(move |tx, outbox: &mut Outbox| {
        let (sde, sender, settlement) = (sde.clone(), sender.clone(), settlement.clone());
        Box::pin(async move {
            settlement.lock_roots_in(tx).await?;
            settlement.settle_in(tx, outbox).await?;
            if !persistence::owned(tx, user, character).await.map_err(db_err)? || transfers::docked(tx, character).await.map_err(db_err)? != station { return Err(invalid()); }
            let _capacity = if hangar { None } else {
                let hull = load_items(tx, &sde, ItemQuery::Id(location)).await.map_err(db_err)?.into_iter().next().ok_or_else(invalid)?;
                if hull.owner_id != character || hull.category_id != i64::from(CATEGORY_SHIP) || !hull.singleton || hull.quantity != 1
                    || match station { Some(station) => hull.location_id != station || hull.flag_id != FLAG_HANGAR,
                        None => Some(hull.location_id) != system || infinity_storage::dao::characters::selection::ship_id(tx, character).await.map_err(db_err)? != Some(location) } { return Err(invalid()); }
                let capacity = hold_storage::check_destination(tx, &sde, character, location, flag, &[Addition { type_id: TYPE_PLEX, singleton: false, quantity: amount }], Replaced::default(), CapacitySource::Current).await?;
                if !capacity.as_ref().and_then(|locks| locks.row(location)).is_some_and(|row|
                    row.owner_id == character && row.location_id == hull.location_id && row.flag_id == hull.flag_id
                        && row.type_id == hull.type_id && row.singleton && row.quantity == 1) { return Err(invalid()); }
                capacity
            };
            let reference = plex::reference(tx).await.map_err(db_err)?;
            let item_id = transfers::insert(tx, TYPE_PLEX, character, location, flag, amount).await.map_err(db_err)?;
            if plex_vault::change_in(tx, outbox, user, Some(character), VaultChange::Add(-i128::from(amount)), VaultContext { kind: VaultKind::InventoryWithdrawal, item_id: Some(item_id), reference: Some(reference) }, audience).await?.is_none() { return Err(notify_error(messages::plex_vault::INSUFFICIENT_BALANCE)); }
            if !hangar { settlement.refresh_cargo_on_commit(outbox); }
            notify_item_change(tx, &sde, outbox, item_id, vec![(IX_LOCATION_ID, Value::Int(0))]).await?;
            outbox.notify_sender(sender, "OnPlexItemAddedToInventory", vec![Value::Int(item_id), Value::Int(reference)]);
            Ok(Value::Int(reference))
        })
    }, |value, outbox| async move { crate::db::outbox::dispatch_client(value, outbox, c) }).await;
    loaded.finish(&db, &world, result, &[]).await
}
