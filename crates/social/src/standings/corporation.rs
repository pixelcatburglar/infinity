//! Corporation NPC standings and composition share one current-member projection.
//! Mirrors standingsvc and standingCompositionScroll; reads raw game.standings and
//! current continuous employment only. Diplomatic contacts and skills are excluded.
use std::collections::BTreeMap;
use infinity_service::{call::{db_err, notify_error, CallError}, values::{keyval, rowset}};
use infinity_storage::{dao::characters::{members, standings::corporation}, Executor};
use infinity_sde::Sde;
use marshal::Value;
use super::policy::{Aggregation, Membership, Policy, Values};

fn npc(sde: &Sde, id: i64) -> bool {
    sde.characters.npc_character(id).is_some() || sde.npc_corporations.get(id).is_some()
        || sde.factions.iter().any(|faction| faction.faction_id == id)
}

async fn contributions(db: &(impl Executor + ?Sized), sde: &Sde, corporation: i64, from: Option<i64>, policy: &Policy, now: i64) -> Result<Vec<corporation::Contribution>, CallError> {
    if sde.npc_corporations.get(corporation).is_some() { return Ok(Vec::new()); }
    let rows = corporation::contributions(db, corporation, from).await.map_err(db_err)?;
    Ok(rows.into_iter().filter(|row| {
        let member = match policy.membership {
            Membership::CurrentContinuous => now.checked_sub(row.joined_at).is_some_and(|age| age >= policy.minimum_membership_ticks),
        };
        let value = match policy.values { Values::NonzeroRaw => row.standing != 0.0 };
        member && value && npc(sde, row.from_id)
    }).collect())
}

pub(super) async fn standings(db: &(impl Executor + ?Sized), sde: &Sde, me: i64, policy: &Policy, now: i64) -> Result<Value, CallError> {
    let Some(org) = members::organization(db, me).await.map_err(db_err)? else { return Ok(rowset(&["fromID", "standing"], vec![])); };
    let rows = contributions(db, sde, org.corporation_id, None, policy, now).await?;
    let mut totals = BTreeMap::<i64, (f64, i64)>::new();
    for row in rows {
        let entry = totals.entry(row.from_id).or_default();
        entry.0 += row.standing;
        entry.1 += 1;
    }
    Ok(rowset(&["fromID", "standing"], totals.into_iter().map(|(from, (sum, count))| {
        let standing = match policy.aggregation { Aggregation::ArithmeticMean => sum / count as f64 };
        vec![Value::Int(from), Value::Float(standing)]
    }).collect()))
}

pub(super) async fn compositions(db: &(impl Executor + ?Sized), sde: &Sde, args: &[Value], policy: &Policy, now: i64) -> Result<Value, CallError> {
    let (from, to) = match args {
        [Value::Int(from), Value::Int(to)] if *from > 0 && *to > 0 => (*from, *to),
        _ => return Err(notify_error(infinity_core::messages::standings::HISTORY_INVALID)),
    };
    if !npc(sde, from) { return Ok(Value::list([])); }
    let mut rows = contributions(db, sde, to, Some(from), policy, now).await?;
    rows.sort_by(|a, b| b.standing.total_cmp(&a.standing).then(a.owner_id.cmp(&b.owner_id)));
    Ok(Value::list(rows.into_iter().map(|row| keyval([
        ("ownerID", Value::Int(row.owner_id)), ("standing", Value::Float(row.standing)),
    ]))))
}
