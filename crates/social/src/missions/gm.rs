//! Closed GM mission selection and missing-cargo settlement.
//! Game mission and item rows remain authoritative; encounter preflight and clearing stay upper.
use super::{Agent, Mission, Kind, STATE_ACCEPTED, inventory::MissionInventory};
use infinity_storage::{transaction::TransactionContext, dao::items::loading::ItemQuery};
use infinity_service::{call::{db_err, CallError}, identity::Identity, outbox::OperationSink};
use infinity_core::{consts::{FLAG_HANGAR, FLAG_CARGO}, messages};
use infinity_sde::Sde;
use marshal::Value;
use std::{collections::BTreeMap, future::Future, sync::Arc};

fn add_requirement(goods: &mut BTreeMap<(i64, i32), i64>, station: i64, type_id: i32, qty: i64) -> Result<(), CallError> {
    let total = goods.entry((station, type_id)).or_default();
    *total = total.checked_add(qty)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("mission cargo requirement overflow")))?;
    Ok(())
}
fn missing_amount(required: i64, available: i128) -> i64 {
    (i128::from(required) - available).clamp(0, i128::from(required.max(0))) as i64
}

pub fn select(selected: Vec<Mission>, agent_selected: bool) -> Result<Vec<Mission>, CallError> {
    if agent_selected && selected.iter().any(|m| m.state == STATE_ACCEPTED && m.kind == Kind::Interaction) {
        return Err(CallError::User { msg: messages::MSG_SLASH_ERROR.into(), dict: vec![("reason".into(), Value::unicode(messages::gm::GM_MISSION_INTERACTION_UNSUPPORTED))] });
    }
    Ok(selected.into_iter().filter(|m| m.state == STATE_ACCEPTED && m.kind != Kind::Interaction).collect())
}

pub fn requirements<'a>(missions: &[Mission], agent: impl Fn(i64) -> Option<&'a Agent>) -> Result<BTreeMap<(i64, i32), i64>, CallError> {
    let mut goods = BTreeMap::new();
    for m in missions {
        if matches!(m.kind, Kind::Courier | Kind::Trade) {
            if let Some((type_id, qty)) = m.cargo {
                let station = agent(m.hand_in_agent()).ok_or_else(|| CallError::Internal(anyhow::anyhow!("mission hand-in agent not found")))?.station_id;
                add_requirement(&mut goods, station, type_id, i64::from(qty))?;
            }
        }
    }
    Ok(goods)
}

/// Caller holds the economy lock through dispatch and its final tracker publication.
/// The returned future stays Send even when post-commit dispatch borrows a live client.
pub fn satisfy_goods<'db, 'sde, C, O, D, DFut>(db: &'db C, sde: &'sde Arc<Sde>, identity: Identity, goods: BTreeMap<(i64, i32), i64>, clears: Vec<(i64, i64)>, dispatch: D) -> impl Future<Output = Result<(), CallError>> + Send + use<'db, 'sde, C, O, D, DFut>
where C: TransactionContext<O>, O: Default + MissionInventory + OperationSink<(i64, i64)>,
    D: FnOnce((), O) -> DFut + Send, DFut: Future<Output = Result<(), CallError>> + Send {
    async move {
        let me = identity.char_id;
        let ship = identity.ship_id.unwrap_or(0);
        let docked = identity.station_id;
        db.transaction(move |tx, outbox: &mut O| {
            let sde = sde.clone();
            let goods = goods.clone();
            let clears = clears.clone();
            Box::pin(async move {
                for clear in clears { outbox.operation(clear); }
                for ((station, type_id), qty) in goods {
                    let cargo_ship = if docked == Some(station) { ship } else { 0 };
                    let rows = infinity_service::items::load_items(tx, &sde, ItemQuery::OwnerTypeTwoLocations(me, type_id, station, FLAG_HANGAR, cargo_ship, FLAG_CARGO)).await.map_err(db_err)?;
                    let available = rows.iter().try_fold(0_i128, |total, item| total.checked_add(i128::from(infinity_service::item_volume::stack_size(item.singleton, item.quantity))))
                        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("mission inventory quantity overflow")))?;
                    let missing = missing_amount(qty, available);
                    if missing > 0 { outbox.deposit(tx, &sde, me, station, type_id, missing).await?; }
                }
                Ok(())
            })
        }, dispatch).await
    }
}

#[cfg(test)]
mod tests;
