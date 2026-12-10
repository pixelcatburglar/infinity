//! Corporation friendly-fire reads, client object encoding and delayed changes.
//! Mirrors `crimewatch/corp_aggression/settings.py` and corporation home controls.
//! Uses game corporation schedules with strict client FILETIME boundaries; no timer jobs.
use super::*;
use infinity_storage::dao::corporations::aggression as dao;
use infinity_storage::dao::corporations::aggression::Settings;

pub fn wire(settings: Settings) -> Value {
    let mut enable = if settings.enabled { Some(0) } else { None };
    let mut disable = if settings.enabled { None } else { Some(0) };
    if let (Some(pending), Some(deadline)) = (settings.pending, settings.change_after) {
        if pending { enable = Some(deadline); } else { disable = Some(deadline); }
    }
    Value::instance("crimewatch.corp_aggression.settings.AggressionSettings", [
        ("_enableAfter", enable.map(Value::Int).unwrap_or(Value::None)),
        ("_disableAfter", disable.map(Value::Int).unwrap_or(Value::None)),
    ])
}
pub async fn read(db: &(impl Executor + ?Sized), sde: &Sde, corp: i64) -> CallResult {
    if sde.npc_corporations.get(corp).is_some() { return Ok(wire(Settings::default())); }
    let settings = dao::get(db, corp).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::aggression::INVALID_CORPORATION))?;
    Ok(wire(settings))
}
pub async fn read_many(db: &(impl Executor + ?Sized), sde: &Sde, value: Option<&Value>) -> CallResult {
    let values = value.and_then(Value::items).ok_or_else(|| notify_error(messages::aggression::INVALID_CORPORATION))?;
    let mut ids = values.iter().map(|v| v.as_int().filter(|id| *id > 0).ok_or_else(|| notify_error(messages::aggression::INVALID_CORPORATION))).collect::<Result<Vec<_>, _>>()?;
    ids.sort_unstable(); ids.dedup();
    let mut rows = dao::for_corps(db, &ids).await.map_err(db_err)?;
    for &id in &ids {
        if sde.npc_corporations.get(id).is_none() && rows.binary_search_by_key(&id, |(found, _)| *found).is_err() {
            return Err(notify_error(messages::aggression::INVALID_CORPORATION));
        }
    }
    rows.extend(ids.into_iter().filter(|id| sde.npc_corporations.get(*id).is_some()).map(|id| (id, Settings::default())));
    rows.sort_unstable_by_key(|(id, _)| *id);
    Ok(Value::Dict(rows.into_iter().map(|(id, settings)| (Value::Int(id), wire(settings))).collect()))
}
/// Called inside the runtime's canonical law-fenced transaction.
pub async fn register_in(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, me: i64, corp: i64, enabled: bool, mark_written: impl FnOnce()) -> Result<Settings, CallError> {
    let invalid = || notify_error(messages::aggression::DIRECTOR_REQUIRED);
    if !is_player_corp(corp) || !registry::lock_admission(db, &[], &[corp], &[me]).await.map_err(db_err)?
        || !permissions::has(db, me, corp, ROLE_DIRECTOR).await? { return Err(invalid()); }
    let old = dao::get(db, corp).await.map_err(db_err)?.ok_or_else(invalid)?;
    let now = filetime_now();
    if old.has_pending(now) { return Err(notify_error(messages::aggression::CHANGE_PENDING)); }
    let effective = old.effective(now);
    let mut new = Settings { enabled: effective, pending: None, change_after: None };
    if effective != enabled {
        new.pending = Some(enabled);
        new.change_after = Some(infinity_core::time::filetime_deadline_from_seconds_saturating(now, infinity_config::game().corporations.friendly_fire_delay_secs));
    }
    if old != new {
        mark_written();
        if !dao::save(db, corp, old, new).await.map_err(db_err)? { return Err(invalid()); }
        for member in infinity_storage::dao::characters::members::active_ids(db, corp).await.map_err(db_err)? {
            outbox.notify_pilot(member, "OnCorpAggressionSettingsChange", vec![wire(new)]);
        }
    }
    Ok(new)
}
