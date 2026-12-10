//! Shared source and matching engine for universal search.
//! Mirrors `searchUtil.py:IsMatch` and `searchOld.py` alias requests. Static
//! names come only from SDE startup projections; dynamic candidates come only
//! from `dao::search`. Mission-agent membership is the existing missions model.
//! Results use ascending (result type, ID) order, independent of source order;
//! A bounded matched-result set retains the earliest entries in that order.
//! QuickQuery deduplicates IDs before admission to the 500-entry set.
//! Upwell structures are unsupported; no static SQL or query cache is used.
//! Solar-system results cover public known space; wormhole results cover the
//! separate public wormhole range. `hideNPC` excludes NPC owners (including
//! factions) and agents, not map locations, stations or inventory types.
//! Live NPC character identities may also be mission agents; grouped results
//! retain both memberships, while QuickQuery projects each ID only once.

use super::matching::Matcher;
use crate::services::missions;
use infinity_core::consts::{search, WORMHOLE_SYSTEM_START, WORMHOLE_SYSTEM_END};
use infinity_sde::Sde;
use infinity_service::call::CallError;
use infinity_storage::{Executor, dao};
use std::collections::BTreeSet;

fn retain(matches: &mut BTreeSet<(i64, i64)>, entry: (i64, i64), quick: bool) {
    if matches.len() == search::MAX_RESULT_COUNT
        && matches.last().is_some_and(|last| entry >= *last) {
        return;
    }
    if quick {
        // Only retained IDs matter; this lookup is bounded by the wire cap.
        if let Some(previous) = matches.iter().find(|&&(_, id)| id == entry.1).copied() {
            if previous <= entry { return; }
            matches.remove(&previous);
        }
    }
    matches.insert(entry);
    if matches.len() > search::MAX_RESULT_COUNT { matches.pop_last(); }
}

/// Inputs have already been validated at the RPC boundary.
pub(super) async fn query(
    ex: &(impl Executor + ?Sized), sde: &Sde, text: &str, groups: &[i64],
    exact: i64, hide_npc: bool, only_alt_name: bool, quick: bool,
) -> Result<BTreeSet<(i64, i64)>, CallError> {
    let mut matches = BTreeSet::new();
    if text.trim().is_empty() { return Ok(matches); }
    let matcher = Matcher::new(text, exact, only_alt_name);
    let requested = |group| groups.contains(&group);
    let mut add = |group, id, name: &str| {
        if matcher.matches(name) {
            retain(&mut matches, (group, id), quick);
        }
        matches.len() == search::MAX_RESULT_COUNT
    };
    if groups.iter().any(|group| matches!(*group, search::CHARACTER | search::CORPORATION | search::ALLIANCE)) {
        let mut after = None;
        'candidates: loop {
            let candidates = dao::search::candidates(ex, groups, after).await?;
            let count = candidates.len();
            if let Some(last) = candidates.last() { after = Some((last.group, last.id)); }
            for row in candidates {
                let full = if matcher.only_alt_name() {
                    row.alt_name.as_deref().is_some_and(|name| add(row.group, row.id, name))
                } else {
                    add(row.group, row.id, &row.name)
                };
                // DAO pages are ordered: later candidates cannot outrank this set.
                if full { break 'candidates; }
            }
            if count < search::MAX_RESULT_COUNT { break; }
        }
    }
    if !hide_npc && requested(search::CORPORATION) {
        if matcher.only_alt_name() {
            for corp in sde.npc_corporations.iter() {
                if let Some(ticker) = corp.ticker.as_deref() { add(search::CORPORATION, corp.corporation_id, ticker); }
            }
        } else {
            for (id, name) in sde.npc_corporations.names() { add(search::CORPORATION, id, name); }
        }
    }
    // Alternate names belong only to corporation tickers and alliance short
    // names. Other static entities do not acquire invented aliases.
    if !matcher.only_alt_name() {
        if !hide_npc && requested(search::FACTION) {
            for (id, name) in sde.factions.names() { add(search::FACTION, id, name); }
        }
        if requested(search::ITEM_TYPE) {
            for (id, name) in sde.types.names() {
                if i32::try_from(id).ok().and_then(|id| sde.types.get(id))
                    .is_some_and(|row| row.published == Some(true)) {
                    add(search::ITEM_TYPE, id, name);
                }
            }
        }
        if groups.iter().any(|group| matches!(*group, search::AGENT | search::CHARACTER
            | search::CONSTELLATION | search::SOLAR_SYSTEM | search::REGION | search::STATION | search::WORMHOLE)) {
            for (id, name) in sde.map.names() {
                if !hide_npc && requested(search::CHARACTER)
                    && sde.characters.npc_character(id).is_some_and(|row| !row.deleted) {
                    add(search::CHARACTER, id, name);
                }
                let group = if sde.map.region(id).is_some() { search::REGION }
                    else if sde.map.constellation(id).is_some() { search::CONSTELLATION }
                    else if sde.map.system(id).is_some() {
                        if !sde.map.is_public_system(id) { continue; }
                        if (WORMHOLE_SYSTEM_START..=WORMHOLE_SYSTEM_END).contains(&id) {
                            search::WORMHOLE
                        } else { search::SOLAR_SYSTEM }
                    } else if sde.map.station(id).is_some() { search::STATION }
                    else if !hide_npc && missions::agent(id).is_some() { search::AGENT }
                    else { continue };
                if requested(group) { add(group, id, name); }
            }
        }
    }
    Ok(matches)
}
