//! PLEX vault withdrawal into the existing personal trade escrow.
//! Mirrors plexVault.py and PlayerTrade (trade ID, None flag, actual counterpart).
//! Uses the account ledger, game.items and game.trade_items in one transaction;
//! cancellation returns physical PLEX to the original station, never to the vault.
use marshal::Value;
use infinity_core::{consts::{FLAG_HANGAR, IX_LOCATION_ID, TYPE_PLEX}, messages};
use infinity_economy::plex_vault::{self, VaultAudience, VaultChange, VaultContext, VaultKind};
use infinity_service::{call::{db_err, notify_error, value_positive_id, Call, CallResult}, items::load_items};
use infinity_storage::dao::{accounts::plex, characters::persistence, items::{loading::ItemQuery, transfers}, trades::{self, TradeItem}};
use crate::{client::Client, db::outbox::Outbox};
use super::{TradeEffect, settle, timeout, trade_mgr};

pub(super) async fn withdraw(c: &mut Client, call: &Call<'_>) -> CallResult {
    let invalid = || notify_error(messages::trade::TRADE_BUSY);
    if call.args.len() != 5 || !matches!(call.args.get(3), Some(Value::None)) { return Err(invalid()); }
    let amount = value_positive_id(call.args.first()).ok_or_else(invalid)?;
    let id = value_positive_id(call.args.get(1)).ok_or_else(invalid)?;
    let other = value_positive_id(call.args.get(4)).ok_or_else(invalid)?;
    let me = c.session.int("charid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let user = c.login.user_id;
    if me == other || user <= 0 { return Err(invalid()); }
    let _lock = infinity_economy::market::lock().await;
    if !c.world.is_online(me) || !c.world.is_online(other) { return Err(invalid()); }
    let sde = c.sde.clone();
    let sender = c.notify_tx.clone();
    let world = c.world.clone();
    let station = c.session.int("stationid").ok_or_else(invalid)?;
    if sde.map.station(station).is_none() { return Err(invalid()); }
    c.db.transaction(move |tx, outbox: &mut Outbox<TradeEffect>| {
        let sde = sde.clone();
        let sender = sender.clone();
        Box::pin(async move {
            let mut trade = trades::get(tx, id).await.map_err(db_err)?.ok_or_else(invalid)?;
            if trade.state != "open" || trade.station != station
                || !((trade.a == me && trade.b == other) || (trade.b == me && trade.a == other))
                || !persistence::owned(tx, user, me).await.map_err(db_err)?
                || transfers::docked(tx, me).await.map_err(db_err)? != Some(station)
                || transfers::docked(tx, other).await.map_err(db_err)? != Some(station) { return Err(invalid()); }
            let reference = plex::reference(tx).await.map_err(db_err)?;
            let item_id = transfers::insert(tx, TYPE_PLEX, me, id, FLAG_HANGAR, amount).await.map_err(db_err)?;
            if plex_vault::change_in(tx, outbox, user, Some(me), VaultChange::Add(-i128::from(amount)), VaultContext {
                kind: VaultKind::DirectTradeWithdrawal { trade_id: id }, item_id: Some(item_id), reference: Some(reference),
            }, VaultAudience::Account).await?.is_none() { return Err(notify_error(messages::plex_vault::INSUFFICIENT_BALANCE)); }
            trades::add_item(tx, id, &TradeItem { id: item_id, owner: me, origin: station, flag: FLAG_HANGAR }).await.map_err(db_err)?;
            let item = load_items(tx, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(invalid)?;
            settle::tell(outbox, &trade, "OnItemChange", vec![infinity_service::items::item_row(&item), infinity_service::items::item_change_dict(vec![(IX_LOCATION_ID, Value::Int(0))]), Value::None]);
            outbox.notify_pilot(other, "OnPrimingNeededForTradeItems", vec![Value::list([Value::Int(item_id)])]);
            trade_mgr::reset(outbox, &mut trade);
            trade.updated_at = infinity_core::time::filetime_now();
            if !trades::update(tx, &trade, trade.updated_at).await.map_err(db_err)? { return Err(invalid()); }
            timeout::refresh(tx, outbox, &trade).await?;
            outbox.operation(TradeEffect::Put(trade));
            outbox.notify_sender(sender, "OnPlexItemAddedToInventory", vec![Value::Int(item_id), Value::Int(reference)]);
            Ok(Value::Int(reference))
        })
    }, |value, outbox| async move { super::dispatch(value, outbox, &world) }).await
}
