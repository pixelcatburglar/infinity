//! Ordinary-station corporation headquarters relocation for `corpStationMgr`.
//! Mirrors docked station office controls and `eveMoniker.GetCorpStationManager`.
//! Updates only game.corporations.station_id and queues member/session refreshes;
//! no office lease, inventory transfer, structure headquarters or fee is involved.
use super::*;
use infinity_service::identity::Identity;

pub async fn move_here<C, O, D>(db: &C, sde: &Sde, identity: Identity, bound_station: i64, dispatch: D) -> CallResult
where C: TransactionContext<O>, O: Default + Notifications, D: FnOnce(Value, O) -> CallResult + Send {
    let invalid = || notify_error(messages::headquarters::INVALID_LOCATION);
    let station = identity.station_id.filter(|id| *id == bound_station && sde.map.station(*id).is_some()).ok_or_else(invalid)?;
    let (corp, me) = (identity.corp_id, identity.char_id);
    if !is_player_corp(corp) { return Err(notify_error(messages::headquarters::DIRECTOR_REQUIRED)); }
    db.transaction(|tx, outbox: &mut O| Box::pin(async move {
        if !registry::lock_admission(tx, &[], &[corp], &[me]).await.map_err(db_err)?
            || !permissions::has(tx, me, corp, ROLE_DIRECTOR).await? { return Err(notify_error(messages::headquarters::DIRECTOR_REQUIRED)); }
        let (docked, _) = registry::exit_facts(tx, me).await.map_err(db_err)?;
        if docked != Some(station) { return Err(invalid()); }
        let old = registry::headquarters(tx, corp).await.map_err(db_err)?.and_then(|row| row.station_id).ok_or_else(invalid)?;
        if old == station { return Ok(Value::None); }
        if !infinity_storage::dao::corporations::aggression::headquarters::move_headquarters(tx, corp, me, old, station).await.map_err(db_err)? { return Err(invalid()); }
        let change = Value::dict([("stationID", Value::tuple([Value::Int(old), Value::Int(station)]))]);
        for member in infinity_storage::dao::characters::members::active_ids(tx, corp).await.map_err(db_err)? {
            outbox.notify_pilot(member, "OnCorporationChanged", vec![Value::Int(corp), change.clone()]);
            outbox.notify_pilot(member, "__session", vec![Value::tuple([Value::str("hqID"), Value::Int(station)])]);
        }
        Ok(Value::None)
    }), |value, outbox| std::future::ready(dispatch(value, outbox))).await
}
