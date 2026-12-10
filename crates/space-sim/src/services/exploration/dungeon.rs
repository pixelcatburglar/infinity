//! Read-only dungeon editor catalogue from the startup SDE.
//! Mirrors `eve/client/script/ui/inflight/dungeoneditor.py`: named dungeons,
//! integer archetype selections with Chinese labels, and resident faction IDs.
//! No request SQL, generated-site selection, editor layouts, editing or state writes.

use std::collections::BTreeSet;
use infinity_core::messages::exploration as text;
use infinity_sde::Sde;
use infinity_service::{call::{Call, CallError, CallResult, notify_error}, values::keyval};
use marshal::Value;
use crate::client::Client;

fn filters(call: &Call<'_>) -> Result<[Option<i64>; 3], CallError> {
    let invalid = || notify_error(text::INVALID_CATALOG_FILTER);
    if !call.args.is_empty() { return Err(invalid()); }
    let Value::Dict(entries) = call.kwargs else { return Err(invalid()); };
    let mut filters = [None; 3];
    let mut seen = [false; 3];
    for (key, value) in entries {
        let index = match key.as_text().as_deref() {
            Some("dungeonID") => 0,
            Some("archetypeID") => 1,
            Some("factionID") => 2,
            _ => return Err(invalid()),
        };
        if seen[index] { return Err(invalid()); }
        seen[index] = true;
        filters[index] = match value {
            Value::None => None,
            Value::Int(id) => Some(*id),
            _ => return Err(invalid()),
        };
    }
    Ok(filters)
}

fn catalogue(dungeons: &infinity_sde::dungeons::Dungeons, call: &Call<'_>) -> CallResult {
    let [id, archetype, faction] = filters(call)?;
    let mut rows = dungeons.iter().filter(|row| {
        row.name_id.is_some()
            && id.is_none_or(|id| row.id == id)
            && archetype.is_none_or(|id| row.archetype == Some(id))
            && faction.is_none_or(|id| row.faction_id == Some(id))
    }).peekable();
    if id.is_some() && rows.peek().is_none() {
        return Err(notify_error(text::DUNGEON_NOT_BROWSABLE));
    }
    Ok(Value::list(rows.map(|row| keyval([
        ("dungeonID", Value::Int(row.id)),
        ("dungeonNameID", row.name_id.map_or(Value::None, Value::Int)),
        ("factionID", row.faction_id.map_or(Value::None, Value::Int)),
    ]))))
}

fn archetypes(sde: &Sde) -> Value {
    let ids: BTreeSet<_> = sde.dungeons.iter().filter(|row| row.name_id.is_some())
        .filter_map(|row| row.archetype).collect();
    Value::list(ids.into_iter().map(|id| {
        let label = sde.dungeons.archetype_title(id).and_then(|title| sde.localization.chinese(title));
        Value::tuple([Value::unicode(label.map(str::to_owned).unwrap_or_else(|| text::archetype_label(id))), Value::Int(id)])
    }))
}

fn factions(sde: &Sde) -> Value {
    let ids: BTreeSet<_> = sde.dungeons.iter().filter(|row| row.name_id.is_some())
        .filter_map(|row| row.faction_id).filter(|id| sde.factions.get(*id).is_some()).collect();
    Value::list(ids.into_iter().map(Value::Int))
}

pub(super) fn dispatch(c: &Client, call: &Call<'_>) -> Option<CallResult> {
    match (call.service, call.method) {
        ("dungeon", "DEGetDungeons") => Some(catalogue(&c.sde.dungeons, call)),
        ("dungeon", "DEGetArchetypes") => Some(Ok(archetypes(&c.sde))),
        ("dungeon", "DEGetFactions") => Some(Ok(factions(&c.sde))),
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-services"))]
pub(in crate::services) mod capture;
#[cfg(all(test, feature = "tests-services"))]
mod tests;
