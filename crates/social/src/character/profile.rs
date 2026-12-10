//! Character profile and personal combat-history projections behind `charMgr`.
//! Mirrors `ccSvc.py`, `corp_dlg_edit_member.py`, local chat and `combatLogPanel.py`.
//! Reads live characters/organizations and immutable killmail/war snapshots through DAOs.
//! No account secrets, cached corporation authority or inferred militia membership are exposed.

use super::*;
use infinity_core::messages;
use infinity_service::call::user_error;
use infinity_storage::dao::{characters, killmails};

/// Existing kill-report read resource bound; each personal history branch gets a full page.
const MAX_RECENT_REPORTS: i64 = 500;

fn denied() -> CallError { user_error(messages::MSG_CRP_ACCESS_DENIED, vec![]) }
fn missing() -> CallError { user_error(messages::MSG_CHARACTER_NOT_FOUND, vec![]) }

pub(super) fn authenticated(user_id: i64) -> Result<(), CallError> {
    if user_id <= 0 { return Err(denied()); }
    Ok(())
}

fn selected<C, R: CharacterRuntime>(c: &Context<'_, C, R>) -> Result<i64, CallError> {
    authenticated(c.user_id)?;
    let me = char_id(c);
    if me <= 0 { return Err(missing()); }
    Ok(me)
}

fn positive_id(value: &Value) -> Result<i64, CallError> {
    match value { Value::Int(id) if *id > 0 => Ok(*id), _ => Err(missing()) }
}

/// Preserve only distinct requested integer keys, with no character ownership restriction.
pub(super) fn request_ids(args: &[Value]) -> Result<Vec<i64>, CallError> {
    let [value] = args else { return Err(denied()) };
    let mut ids = value.items().ok_or_else(denied)?.iter().map(positive_id).collect::<Result<Vec<_>, _>>()?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub(super) async fn creation_date<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    let me = selected(c)?;
    if !args.is_empty() { return Err(denied()); }
    let row = characters::profile::creation_date(c.db, me).await.map_err(db_err)?.ok_or_else(missing)?;
    // ccSvc subtracts this naive UTC datetime from datetime.now(), not a FILETIME integer.
    Ok(Value::reduce("datetime.datetime", vec![
        Value::Int(row.year as i64), Value::Int(row.month as i64), Value::Int(row.day as i64),
        Value::Int(row.hour as i64), Value::Int(row.minute as i64), Value::Int(row.second as i64),
        Value::Int(row.microsecond as i64),
    ], None))
}

pub(super) async fn private_info<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    let me = selected(c)?;
    let [target] = args else { return Err(denied()) };
    let target = positive_id(target)?;
    let row = characters::profile::private_info(c.db, me, target, FILETIME_SECOND, FILETIME_UNIX_EPOCH)
        .await.map_err(db_err)?.ok_or_else(denied)?;
    Ok(keyval([
        ("characterID", Value::Int(row.character_id)),
        ("gender", Value::Int(row.gender_id as i64)),
        ("raceID", Value::Int(row.race_id as i64)),
        ("createDateTime", Value::Int(row.created)),
    ]))
}

pub(super) async fn organizations<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    authenticated(c.user_id)?;
    let ids = request_ids(args)?;
    let rows = characters::members::organization_info(c.db, &ids).await.map_err(db_err)?;
    Ok(Value::Dict(rows.into_iter().map(|row| (
        Value::Int(row.character_id),
        keyval([
            ("corporationID", Value::Int(row.corporation_id)),
            ("allianceID", row.alliance_id.map(Value::Int).unwrap_or(Value::None)),
            ("warFactionID", Value::None),
        ]),
    )).collect()))
}

pub(super) async fn recent_kills_and_losses<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    let me = selected(c)?;
    let [num, cursor] = args else { return Err(denied()) };
    let num = match num { Value::Int(num) => (*num).clamp(1, MAX_RECENT_REPORTS), _ => return Err(denied()) };
    let before = match cursor { Value::None => None, Value::Int(id) => Some(*id), _ => return Err(denied()) };
    let mut rows = killmails::recent_final_kills(c.db, me, before, num).await.map_err(db_err)?;
    rows.extend(killmails::recent_character_losses(c.db, me, before, num).await.map_err(db_err)?);
    rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.kill_id));
    rows.dedup_by_key(|row| row.kill_id);
    if rows.is_empty() { return Ok(Value::list([])); }
    let ids: Vec<_> = rows.iter().map(|row| row.kill_id).collect();
    let projections = killmails::wars::by_kills(c.db, &ids).await.map_err(db_err)?;
    let wars = infinity_service::killmails::minimum_wars(&projections);
    Ok(Value::list(rows.into_iter().map(|row| {
        let war_id = wars.get(&row.kill_id).copied();
        infinity_service::killmails::killmail_value(row, war_id)
    })))
}
