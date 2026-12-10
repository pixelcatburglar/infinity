//! Sovereignty projections for `sovereignty.data_types` and `sovSvc`.
//! Values come from committed Hub, system, policy and history rows plus the
//! projected development view and frozen reinforcement campaign rows.
use marshal::{DbRowDescriptor, DbType, Value};
use {infinity_storage::dao::sovereignty::{history::HistoryRow, policy::PolicyRow, structures::HubRow, systems::SystemRow}}; use infinity_service::values::{crowset, keyval, rowset}; use infinity_service::call::{db_err, CallError};
use super::indices::model::DevelopmentView;
use infinity_storage::dao::sovereignty::campaigns::CampaignRow;
use infinity_core::consts::sovereignty::ATTACKING_TEAM;

fn campaign_for<'a>(h: &HubRow, campaigns: &'a [CampaignRow]) -> Option<&'a CampaignRow> {
    campaigns.iter().find(|c| c.source_item_id == h.structure.item_id && c.ownership_epoch == h.system.ownership_epoch && (c.state == 0 || c.state == 1))
}

fn campaign_scores(c: &CampaignRow) -> Value {
    // The client displays fractions; durable campaign arithmetic uses integer percent units.
    Value::Dict(vec![
        (Value::Int(c.defender_id), Value::Float(c.defender_score as f64 / 100.0)),
        (Value::Int(ATTACKING_TEAM), Value::Float((100 - c.defender_score) as f64 / 100.0)),
    ])
}

/// `entosisCommandNode.campaign_sourceInfo` positional contract.
pub(crate) fn campaign_source(c: &CampaignRow) -> Value {
    Value::tuple([Value::Int(c.source_system_id), Value::Int(c.event_type), Value::Int(c.source_item_id), Value::Int(c.defender_id)])
}

fn optional(id: Option<i64>) -> Value { id.map_or(Value::None, Value::Int) }

fn window_for(windows: &[infinity_storage::dao::sovereignty::windows::WindowRow], system: i64, epoch: i64) -> Option<&infinity_storage::dao::sovereignty::windows::WindowRow> {
    let now = infinity_core::time::filetime_now();
    windows.iter().filter(|row| row.system_id == system && row.ownership_epoch == epoch && row.state != 2 && (row.state == 1 || row.ends_at > now))
        .min_by_key(|row| (row.state != 1, row.day))
}

pub(crate) fn system_claim(row: &SystemRow) -> Value {
    match (row.hub_item_id, row.claim_corporation_id, row.alliance_id) {
        (Some(hub), Some(corporation), Some(alliance)) => Value::reduce("sovereignty.data_types.SovClaimInfo", vec![Value::Int(hub), Value::Int(corporation), Value::Int(alliance)], None),
        _ => Value::None,
    }
}

pub(crate) fn hub(row: Option<&SystemRow>) -> Value {
    match row.and_then(|r| Some((r.hub_item_id?, r.claim_corporation_id?, r.alliance_id?, r.claim_time?))) {
        Some((hub, corporation, alliance, time)) => Value::reduce("sovereignty.data_types.SovHubInfo", vec![Value::Int(hub), Value::Int(corporation), Value::Int(alliance), Value::Int(time)], None),
        None => Value::None,
    }
}

/// Complete physical structure list, including unclaimed neutral Hubs.
/// `development` is `Some` only while the whole index capability serves; every
/// Hub then requires exactly one valid view. `None` omits `defenseMultiplier`,
/// never a fabricated value.
pub(crate) fn structures(hubs: &[HubRow], policies: &[PolicyRow], development: Option<&[DevelopmentView]>, windows: &[infinity_storage::dao::sovereignty::windows::WindowRow], campaigns: &[CampaignRow]) -> Result<Vec<Value>, CallError> {
    hubs.iter().map(|h| {
        let capital = h.system.alliance_id.is_some_and(|alliance| policies.iter().any(|p| p.alliance_id == alliance && p.current_capital_system == Some(h.system.system_id)));
        let campaign = campaign_for(h, campaigns);
        let mut fields = vec![
            ("itemID", Value::Int(h.structure.item_id)), ("typeID", Value::Int(i64::from(h.type_id))),
            ("solarSystemID", Value::Int(h.system.system_id)), ("corporationID", Value::Int(h.owner_id)),
            ("ownerID", Value::Int(h.owner_id)), ("allianceID", optional(h.system.alliance_id)),
            ("isCapital", Value::Bool(capital)), ("campaignState", campaign.map_or(Value::None, |c| Value::tuple([Value::Int(c.event_type), Value::Int(c.defender_id), Value::Int(c.starts_at), campaign_scores(c)]))),
            ("vulnerabilityState", if campaign.is_some() { Value::None } else { window_for(windows, h.system.system_id, h.system.ownership_epoch).map_or(Value::None, |window| Value::tuple([Value::Int(window.starts_at), Value::Int(window.ends_at)])) }),
        ];
        if let Some(views) = development {
            let mut matching = views.iter().filter(|view| view.system_id == h.system.system_id);
            let (Some(view), None) = (matching.next(), matching.next()) else {
                return Err(db_err(anyhow::anyhow!("development projection does not cover sovereignty Hub")));
            };
            if ![view.military_points, view.industrial_points, view.strategic_seconds, view.military.remainder, view.industrial.remainder, view.strategic.remainder, view.defense_multiplier].iter().all(|value| value.is_finite()) || view.military_points < 0.0 || view.industrial_points < 0.0 || view.strategic_seconds < 0.0 || view.defense_multiplier <= 0.0 {
                return Err(db_err(anyhow::anyhow!("invalid development defense multiplier")));
            }
            fields.push(("defenseMultiplier", Value::Float(campaign.map_or(view.defense_multiplier, |c| c.adm))));
        }
        if development.is_none() {
            if let Some(c) = campaign { fields.push(("defenseMultiplier", Value::Float(c.adm))); }
        }
        Ok(keyval(fields))
    }).collect()
}

pub(crate) fn alliance_structures(hubs: &[HubRow], windows: &[infinity_storage::dao::sovereignty::windows::WindowRow], campaigns: &[CampaignRow]) -> Value {
    let header = DbRowDescriptor::new([
        ("structureID", DbType::I8), ("solarSystemID", DbType::I8), ("corporationID", DbType::I8),
        ("campaignStartTime", DbType::FileTime), ("campaignEventType", DbType::I4),
        ("campaignOccupancyLevel", DbType::R8), ("vulnerableStartTime", DbType::FileTime),
        ("vulnerableEndTime", DbType::FileTime), ("vulnerabilityOccupancyLevel", DbType::R8),
    ]);
    let rows: Vec<Value> = hubs.iter().map(|h| {
        let campaign = campaign_for(h, campaigns);
        let window = window_for(windows, h.system.system_id, h.system.ownership_epoch);
        header.row(&[Value::Int(h.structure.item_id), Value::Int(h.system.system_id), Value::Int(h.owner_id),
            optional(campaign.map(|c| c.starts_at)), optional(campaign.map(|c| c.event_type)), campaign.map_or(Value::None, |c| Value::Float(c.adm)),
            optional(window.map(|row| row.starts_at)), optional(window.map(|row| row.ends_at)),
            window.map_or(Value::None, |row| Value::Float(row.adm))])
    }).collect();
    let scores = DbRowDescriptor::new([("sourceItemID", DbType::I8), ("teamID", DbType::I8), ("score", DbType::R8)]);
    let score_rows = hubs.iter().filter_map(|h| campaign_for(h, campaigns)).flat_map(|c| [
        scores.row(&[Value::Int(c.source_item_id), Value::Int(c.defender_id), Value::Float(c.defender_score as f64 / 100.0)]),
        scores.row(&[Value::Int(c.source_item_id), Value::Int(ATTACKING_TEAM), Value::Float((100 - c.defender_score) as f64 / 100.0)]),
    ]).collect();
    Value::tuple([crowset(&header, rows.clone()), crowset(&header, rows), crowset(&scores, score_rows)])
}

pub(crate) fn capital(policy: Option<&PolicyRow>) -> Value {
    keyval([("currentCapitalSystem", optional(policy.and_then(|p| p.current_capital_system))), ("newCapitalSystem", optional(policy.and_then(|p| p.pending_capital_system))), ("newCapitalSystemValidAfter", optional(policy.and_then(|p| p.pending_effective_at)))])
}

pub(crate) fn prime(policy: &PolicyRow, initial: i64) -> Value {
    keyval([("currentPrimeHour", Value::Int(policy.current_prime_hour.unwrap_or(initial))),
        ("newPrimeHour", optional(policy.pending_prime_hour)),
        ("newPrimeHourValidAfter", optional(policy.prime_valid_after))])
}

pub(crate) fn alliance_systems(rows: &[SystemRow]) -> Value {
    rowset(&["solarSystemID", "allianceID"], rows.iter().filter_map(|r| Some(vec![Value::Int(r.system_id), Value::Int(r.alliance_id?)] )).collect())
}

pub(crate) fn current_map(ids: &[i64], rows: &[SystemRow]) -> Value {
    let by_system: std::collections::HashMap<_, _> = rows.iter().map(|r| (r.system_id, r)).collect();
    rowset(&["locationID", "corporationID", "allianceID", "claimTime"], ids.iter().map(|id| {
        let row = by_system.get(id);
        vec![Value::Int(*id), optional(row.and_then(|r| r.claim_corporation_id)), optional(row.and_then(|r| r.alliance_id)), optional(row.and_then(|r| r.claim_time))]
    }).collect())
}

pub(crate) fn history(rows: &[HistoryRow]) -> Value {
    rowset(&["solarSystemID", "stationID", "oldOwnerID", "ownerID"], rows.iter().filter(|r| r.old_alliance_id != r.new_alliance_id).map(|r| vec![Value::Int(r.system_id), Value::None, optional(r.old_alliance_id), optional(r.new_alliance_id)]).collect())
}

#[cfg(all(test, feature = "tests-services"))]
mod campaign_tests;
