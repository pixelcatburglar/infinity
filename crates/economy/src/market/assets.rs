//! Asset source, delivery and refund policy for `marketProxy`
//! (`eve/client/script/ui/services/marketsvc.py`). Uses game item and office DAOs and SDE
//! types. Corporate buys go to Deliveries at the fill station without an office; refunds
//! return to the original active office/flag at that station, otherwise to
//! same-station Deliveries. Structures and shared ship bays are not market destinations
//! or sources, and asset ownership is not implicitly transferred between owners.
//! Corporation locks and vote-case reservations bind singleton originals only;
//! singletons are refused below, so sell sources need no extra lock or query.
//! Sell sources also refuse runtime bindings anywhere in the item tree before escrow.
use super::{db_err, notify_error, CallError, Order, TradeParty, DepositReceipt, MarketInventory, Notifications, PlexNotices};
use infinity_core::consts::{FLAG_CORP_DELIVERIES, FLAG_CORP_SAG1, CORP_HANGAR_DIVISIONS, FLAG_HANGAR};
use infinity_storage::dao::items::loading::{Item, ItemQuery};
use infinity_storage::Executor;
use infinity_core::messages;
use infinity_sde::Sde;
use infinity_service::{items, call::user_error};
use infinity_service::inventory::{office_at, may_take_corp_hangar, corp_item_viewers};
use crate::plex_vault::{self, VaultAudience, VaultChange, VaultContext, VaultKind};
use marshal::Value;
use std::sync::Arc;

pub(super) async fn source(ex: &(impl Executor + ?Sized), sde: &Sde, party: TradeParty, item_id: i64, station: i64, type_id: i64, quantity: i64, office: Option<i64>) -> Result<Item, CallError> {
    let refuse = || notify_error(messages::MARKET_SELL_ITEM_MUST_BE_IN_STATION_HANGAR);
    let item = items::load_items(ex, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.pop().ok_or_else(refuse)?;
    if item.owner_id != party.financial.id || i64::from(item.type_id) != type_id || quantity <= 0 || quantity > item.quantity { return Err(refuse()); }
    if party.financial.id == party.issuer {
        if office.is_some() || item.location_id != station || item.flag_id != FLAG_HANGAR { return Err(refuse()); }
    } else {
        if office != Some(item.location_id) || !(FLAG_CORP_SAG1..FLAG_CORP_SAG1 + CORP_HANGAR_DIVISIONS).contains(&item.flag_id)
            || office_at(ex, party.financial.id, station).await? != Some(item.location_id)
            || !may_take_corp_hangar(ex, party.issuer, party.financial.id, station, item.flag_id).await? { return Err(refuse()); }
    }
    // Corporation locks and vote-case reservations bind singleton blueprint
    // originals only; a non-singleton blueprint stack cannot carry either fact,
    // so no lock or reservation check is needed here. The busy-job check is the
    // existing serialized read: install and delivery hold the blueprint's row
    // lock through their writes, and the order's guarded quantity write in
    // take_items revalidates owner, location, flag, singleton and quantity.
    if infinity_storage::dao::industry::has_active_blueprint_job(ex, &[item.item_id]).await.map_err(db_err)? { return Err(notify_error(messages::industry::BLUEPRINT_ACTIVE)); }
    if !infinity_service::soul_bound::transfer_allowed(ex, &[item.item_id], 0).await? {
        return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
    }
    if item.singleton { return Err(user_error(messages::MSG_REPACKAGE_BEFORE_SELLING, vec![("item".into(), Value::Int(type_id))])); }
    Ok(item)
}

async fn receipt(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), party: TradeParty, item: &Item) -> Result<(), CallError> {
    let recipients = if party.financial.id == party.issuer { vec![party.issuer] } else { corp_item_viewers(ex, item).await? };
    for character in recipients {
        outbox.notify_pilot(character, "OnMarketItemReceived", vec![Value::Int(item.item_id), Value::Int(i64::from(item.type_id)), Value::Int(i64::from(item.flag_id)), Value::Int(item.location_id)]);
    }
    Ok(())
}

async fn deposit(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut (impl Notifications + MarketInventory + ?Sized), party: TradeParty, location: i64, flag: i32, type_id: i32, quantity: i64) -> Result<(), CallError> {
    let deposited = outbox.deposit(ex, sde, party.financial.id == party.issuer, party.financial.id, location, flag, type_id, quantity, None).await?;
    for item in deposited.items() { receipt(ex, outbox, party, item).await?; }
    Ok(())
}

pub(super) async fn deliver(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut (impl Notifications + MarketInventory + PlexNotices + ?Sized), party: TradeParty, station: i64, type_id: i32, quantity: i64, vault_user_id: Option<i64>, order_id: i64, fill_id: i64) -> Result<(), CallError> {
    if type_id == infinity_core::consts::TYPE_PLEX && party.financial.id == party.issuer {
        let user_id = vault_user_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing market vault account")))?;
        let context = VaultContext { kind: VaultKind::MarketFill { order_id, trade_id: fill_id }, item_id: None, reference: None };
        plex_vault::change_in(ex, outbox, user_id, Some(party.issuer), VaultChange::Add(i128::from(quantity)), context, VaultAudience::Account).await?
            .ok_or_else(|| notify_error(infinity_core::messages::MARKET_ORDER_CLOSED))?;
        return Ok(());
    }
    let flag = if party.financial.id == party.issuer { FLAG_HANGAR } else { FLAG_CORP_DELIVERIES };
    deposit(ex, sde, outbox, party, station, flag, type_id, quantity).await
}

pub(super) async fn refund(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut (impl Notifications + MarketInventory + PlexNotices + ?Sized), order: &Order, party: TradeParty) -> Result<(), CallError> {
    if order.type_id == infinity_core::consts::TYPE_PLEX && order.corporation_id.is_none() {
        let user_id = order.vault_user_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing market vault account")))?;
        let context = VaultContext { kind: VaultKind::MarketRefund { order_id: order.id }, item_id: None, reference: None };
        plex_vault::change_in(ex, outbox, user_id, Some(party.issuer), VaultChange::Add(i128::from(order.vol_remaining)), context, VaultAudience::Account).await?
            .ok_or_else(|| notify_error(infinity_core::messages::MARKET_ORDER_CLOSED))?;
        return Ok(());
    }
    let (location, flag) = match (order.corporation_id, order.source_location_id, order.source_flag_id) {
        (Some(corp), Some(location), Some(flag))
            if (FLAG_CORP_SAG1..FLAG_CORP_SAG1 + CORP_HANGAR_DIVISIONS).contains(&flag)
                && office_at(ex, corp, order.at.id).await? == Some(location) => (location, flag),
        (Some(_), _, _) => (order.at.id, FLAG_CORP_DELIVERIES),
        _ => (order.at.id, FLAG_HANGAR),
    };
    deposit(ex, sde, outbox, party, location, flag, order.type_id, order.vol_remaining).await
}
