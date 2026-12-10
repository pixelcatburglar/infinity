//! LPStoreMgr mirrors `eve/client/script/ui/station/loyaltyPointStore/lpStoreSvc.py`.
//! Imported `game.lp_offers`, loaded once at startup into the SDE snapshot, are
//! authoritative; a globally empty catalogue uses retail-derived faction offers.
//! Purchases use `game.lp_balances`, wallets and the character's station hangar
//! even when a corporation pays. Analysis Kredits cannot be spent, so offers
//! requiring them remain visible but cannot be purchased.
//! Bound required items bind the purchased reward to the consuming character.
use super::change_lp;
use infinity_service::call::{db_err, notify_error, CallError, CallResult}; use infinity_service::values::keyval;
use std::future::Future;
use infinity_storage::transaction::TransactionContext;
use infinity_economy::{market::MarketInventory, wallets::WalletEvents};
use infinity_service::identity::Identity;
use super::LoyaltyEvents;
use std::sync::Arc;
use infinity_sde::Sde;
use infinity_sde::lp_offers::Offer;
use infinity_storage::dao::items::{loading::Item, quantities::{self, QuantityChange}};
use infinity_core::messages;
use infinity_core::consts::IX_STACK_SIZE;
use marshal::Value;
use std::borrow::Cow;
use std::collections::BTreeMap;
use tracing::info;

/// Server fallback policy: retail ISK value per LP.
const ISK_VALUE_PER_LP: f64 = 2000.0;
/// Server fallback policy: ISK charged per LP.
const ISK_PER_LP: i64 = 1000;
/// SDE metaGroups: faction.
const META_GROUP_FACTION: f64 = 4.0;
/// Server fallback policy: LP price increment.
const LP_PRICE_INCREMENT: i64 = 25;
/// Server fallback policy: minimum LP price.
const MIN_LP_PRICE: i64 = 100;
/// Server policy: maximum quantity per purchase.
const MAX_OFFER_COUNT: i64 = 1000;

fn fallback(sde: &infinity_sde::Sde, corp: i64) -> Vec<Offer> {
    let Some(race) = sde.npc_corporations.get(corp).and_then(|c| c.race_id) else { return Vec::new() };
    let prices = &sde.prices;
    let mut offers = Vec::new();
    for t in sde.types.iter() {
        if t.race_id.map(i64::from) != Some(race) || t.published != Some(true) || t.market_group_id.is_none() { continue; }
        let Some(average) = prices.get(t.type_id).map(|p| p.average).filter(|p| infinity_sde::prices::positive_price(*p)) else { continue };
        for attr in sde.dogma.attributes_by_name("metaGroupID") {
            if t.attribute(attr.attribute_id) != Some(META_GROUP_FACTION) { continue; }
            let units = ((average / ISK_VALUE_PER_LP) / LP_PRICE_INCREMENT as f64).round() as i64;
            let Some(lp) = units.checked_mul(LP_PRICE_INCREMENT).map(|lp| lp.max(MIN_LP_PRICE)) else { continue };
            let Some(isk) = lp.checked_mul(ISK_PER_LP) else { continue };
            offers.push(Offer { corporation_id: corp, offer_id: i64::from(t.type_id), type_id: t.type_id, quantity: 1, lp_cost: lp, isk_cost: isk, ak_cost: 0, required_items: Vec::new() });
        }
    }
    offers
}

pub fn offers(sde: &infinity_sde::Sde, corp: i64) -> Cow<'_, [Offer]> {
    if sde.npc_corporations.get(corp).is_none() { return Cow::Borrowed(&[]); }
    if sde.lp_offers.is_empty() { Cow::Owned(fallback(sde, corp)) }
    else { Cow::Borrowed(sde.lp_offers.list(corp)) }
}

pub fn wire(offer: &Offer) -> Value {
    keyval([
        ("offerID", Value::Int(offer.offer_id)), ("corpID", Value::Int(offer.corporation_id)),
        ("typeID", Value::Int(i64::from(offer.type_id))), ("qty", Value::Int(i64::from(offer.quantity))),
        ("lpCost", Value::Int(offer.lp_cost)), ("iskCost", Value::Int(offer.isk_cost)),
        ("akCost", Value::Int(offer.ak_cost)),
        ("reqItems", Value::list(offer.required_items.iter().map(|r| Value::tuple([Value::Int(i64::from(r.type_id)), Value::Int(i64::from(r.quantity))])))),
        ("requiredStandings", Value::None),
    ])
}

struct Cost { lp: i64, isk: i64, output: i64, items: BTreeMap<i32, i64> }
fn scale(offer: &Offer, count: i64) -> Option<Cost> {
    if !(1..=MAX_OFFER_COUNT).contains(&count) || offer.quantity <= 0 || offer.type_id <= 0 || offer.lp_cost < 0 || offer.isk_cost < 0 || offer.ak_cost < 0 { return None; }
    offer.ak_cost.checked_mul(count)?;
    let output = i64::from(offer.quantity).checked_mul(count)?;
    let mut items = BTreeMap::<i32, i64>::new();
    for r in &offer.required_items {
        if r.type_id <= 0 || r.quantity <= 0 { return None; }
        let n = i64::from(r.quantity).checked_mul(count)?;
        let total = items.entry(r.type_id).or_default();
        *total = total.checked_add(n)?;
    }
    let isk = offer.isk_cost.checked_mul(count)?;
    Some(Cost { lp: offer.lp_cost.checked_mul(count)?, isk, output, items })
}

fn plan(items: &[Item], required: &BTreeMap<i32, i64>) -> Option<BTreeMap<i64, QuantityChange>> {
    let mut left = required.clone();
    let mut changes = BTreeMap::new();
    for item in items {
        let Some(remaining) = left.get_mut(&item.type_id) else { continue };
        let take = (*remaining).min(item.quantity);
        if take <= 0 { continue; }
        *remaining -= take;
        let quantity = item.quantity - take;
        changes.insert(item.item_id, QuantityChange::new(item, (quantity > 0).then_some(quantity)));
    }
    left.values().all(|&n| n == 0).then_some(changes)
}

pub async fn take_offer<O, D, DFut>(db: &impl TransactionContext<O>, sde: &Arc<Sde>, identity: Identity, account_key: Option<i64>, corp: i64, offer_id: i64, count: i64, corporation: bool, dispatch: D) -> CallResult
where O: Default + MarketInventory + WalletEvents + LoyaltyEvents,
    D: FnOnce((), O) -> DFut + Send, DFut: Future<Output = Result<(), CallError>> + Send {
    let me = identity.char_id;
    let fact_ship = identity.ship_id.filter(|id| *id > 0);
    let fact_system = identity.system_id.filter(|id| *id > 0);
    let Some(station) = identity.station_id.filter(|&id| sde.map.station(id).is_some()) else { return Err(notify_error(messages::STATION_DOCK_REQUIRED_FOR_LP_STORE)); };
    if sde.npc_corporations.get(corp).is_none() { return Err(notify_error(messages::LP_OFFER_UNAVAILABLE)); }
    let (owner, key) = if corporation {
        let (owner, _) = infinity_service::corporation::membership(db, me).await?;
        let key = account_key.and_then(|n| i32::try_from(n).ok()).filter(|&n| infinity_economy::corpwallet::valid_key(n));
        let Some(key) = key else { return Err(notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED)); };
        if !infinity_service::corporation::is_player_corp(owner) || !infinity_economy::corpwallet::may_take(db, me, owner, key).await? { return Err(notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED)); }
        (owner, Some(key))
    } else { (me, None) };
    let _trading = infinity_economy::market::lock().await;
    db.transaction(|tx, outbox| {
        let sde = sde.clone();
        Box::pin(async move {
            let fallback_offers = sde.lp_offers.is_empty().then(|| fallback(&sde, corp));
            let offer = match &fallback_offers {
                Some(offers) => offers.iter().find(|o| o.offer_id == offer_id),
                None => sde.lp_offers.get(corp, offer_id),
            };
            let Some(offer) = offer else { return Err(notify_error(messages::LP_OFFER_UNAVAILABLE)); };
            let Some(cost) = scale(offer, count) else { return Err(notify_error(messages::LP_OFFER_UNAVAILABLE)); };
            if offer.ak_cost != 0 { return Err(notify_error(messages::loyalty::ANALYSIS_KREDITS_UNAVAILABLE)); }
            let types: Vec<i32> = cost.items.keys().copied().collect();
            let items = infinity_storage::dao::items::loyalty::requirement_stacks(tx, &sde, me, station, &types).await.map_err(db_err)?;
            let Some(changes) = plan(&items, &cost.items) else { return Err(notify_error(messages::INSUFFICIENT_ITEM_QUANTITY)); };
            let consumed: Vec<_> = changes.keys().copied().collect();
            let binding_owner = infinity_service::soul_bound::inheritance(tx, &consumed, me).await?;
            if !quantities::apply(tx, &changes).await.map_err(db_err)? { return Err(notify_error(messages::INSUFFICIENT_ITEM_QUANTITY)); }
            for item in items {
                if let Some(change) = changes.get(&item.item_id) {
                    if change.quantity.is_none() { infinity_service::items::notify_item_removed(outbox, item); }
                    else { infinity_service::items::notify_item_change(tx, &sde, outbox, item.item_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity))]).await?; }
                }
            }
            let isk = infinity_core::isk::IskAmount::from_whole_isk(i128::from(cost.isk)).ok_or(infinity_core::isk::AmountError)?;
            if let Some(key) = key { infinity_economy::wallets::corp_debit(tx, outbox, owner, key, isk).await?; }
            else { infinity_economy::wallets::debit(tx, outbox, owner, isk).await?; }
            change_lp(tx, outbox, owner, corp, -cost.lp, corporation, super::LoyaltyMutation {
                reason: infinity_service::facts::LoyaltyReason::StorePurchase,
                occurred_at: infinity_core::time::filetime_now(),
                context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: fact_ship, ship_type_id: None, system_id: fact_system, station_id: Some(station), origin: infinity_service::facts::FactOrigin::Natural },
            }).await?;
            outbox.deposit(tx, &sde, true, me, station, infinity_core::consts::FLAG_HANGAR, offer.type_id, cost.output, binding_owner).await?;
            Ok(())
        })
    }, dispatch).await?;
    info!("lp store: {me} bought {count} offers from {corp}");
    Ok(Value::Bool(true))
}


#[cfg(test)]
mod tests;
