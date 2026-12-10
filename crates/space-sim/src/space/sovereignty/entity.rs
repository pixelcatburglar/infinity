//! Physical sovereignty Hub and command-node projections in the destiny ballpark.
//! Geometry comes from the loaded SDE; score data comes from the committed capture row.
//! Both use the same rigid-entity constructor and ordinary targeting/warp balls.
//! Command nodes have no physics component: system-wide discoverability is an
//! explicit server campaign policy, admitted by the ordinary global roster.
use {infinity_storage::dao::sovereignty::{capture::CaptureRow, structures::HubRow}, crate::space::{Ball, MODE_RIGID, WarpState}};
use infinity_core::vector::V3;
use anyhow::{ensure, Context};
use marshal::Value;

fn optional(id: Option<i64>) -> Value { id.map(Value::Int).unwrap_or(Value::None) }

pub(super) fn score_value(capture: &CaptureRow) -> Value {
    Value::tuple([optional(capture.controlling_team), optional(capture.scoring_team),
        Value::tuple([Value::Float(capture.score), Value::Int(capture.score_sim_time), Value::Float(capture.rate), Value::Bool(capture.blocked)]),
        Value::Int(capture.defender_team)])
}

pub(super) fn ball(sde: &infinity_sde::Sde, hub: &HubRow, capture: &CaptureRow, ms: i64) -> anyhow::Result<Ball> {
    let definition = sde.sovereignty.hub();
    let row = &hub.system;
    ensure!(row.hub_item_id == Some(hub.structure.item_id) && row.system_id == hub.structure.system_id
        && capture.target_item_id == hub.structure.item_id && capture.system_id == row.system_id
        && capture.ownership_epoch == row.ownership_epoch && hub.structure.source_item_id > 0
        && hub.type_id == definition.type_id && hub.owner_id == row.claim_corporation_id.unwrap_or(definition.deploy.default_owner)
        && row.claim_corporation_id.is_some() == row.alliance_id.is_some()
        && capture.defender_team == row.alliance_id.unwrap_or(infinity_core::consts::OWNER_UNOWNED)
        && capture.content_namespace == hub.structure.content_namespace && capture.content_version == hub.structure.content_version,
        "inconsistent sovereignty Hub snapshot");
    let pos = [hub.x.context("missing Hub x")?, hub.y.context("missing Hub y")?, hub.z.context("missing Hub z")?];
    ensure!(pos.iter().all(|v| v.is_finite()) && capture.score.is_finite() && capture.rate.is_finite()
        && capture.capture_time_seconds.is_finite() && capture.capture_time_seconds > 0.0
        && capture.defensive_regen_rate.is_finite() && capture.defensive_regen_rate >= 0.0,
        "invalid sovereignty Hub coordinates or capture data");
    let mut ball = rigid(sde, hub.structure.item_id, hub.type_id, hub.owner_id, pos, definition.is_always_global, ms)?;
    ball.corp_id = row.claim_corporation_id.unwrap_or(hub.owner_id);
    ball.alliance_id = row.alliance_id.unwrap_or(-1);
    ball.slim = vec![("corpID", optional(row.claim_corporation_id)), ("allianceID", optional(row.alliance_id)), ("entosis_score", score_value(capture))];
    Ok(ball)
}

pub(super) fn node(sde: &infinity_sde::Sde, publication: &crate::services::sovereignty::NodePublication, ms: i64) -> anyhow::Result<Ball> {
    let definition = sde.sovereignty.command_node().context("missing command node component")?;
    let node = &publication.node;
    let campaign = &publication.campaign;
    let capture = &publication.capture;
    ensure!(campaign.state == 1 && node.campaign_id == campaign.campaign_id && node.type_id == definition.type_id
        && node.item_id == capture.target_item_id && node.system_id == capture.system_id
        && capture.ownership_epoch == campaign.ownership_epoch && capture.defender_team == campaign.defender_id
        && capture.content_namespace == campaign.content_namespace && capture.content_version == campaign.content_version
        && capture.score.is_finite() && (0.0..=1.0).contains(&capture.score) && capture.rate.is_finite()
        && capture.capture_time_seconds.is_finite() && capture.capture_time_seconds > 0.0
        && capture.defensive_regen_rate.is_finite() && capture.defensive_regen_rate >= 0.0
        && campaign.adm.is_finite() && campaign.adm >= 1.0, "inconsistent command node publication");
    let mut ball = rigid(sde, node.item_id, node.type_id, infinity_core::consts::OWNER_UNOWNED, [node.x, node.y, node.z], true, ms)?;
    ball.slim = vec![("entosis_score", score_value(capture)), ("campaign_sourceInfo", crate::services::sovereignty::wire::campaign_source(campaign))];
    Ok(ball)
}

/// Shared rigid sovereignty entity geometry; no ship fit or duplicate ball model.
fn rigid(sde: &infinity_sde::Sde, id: i64, type_id: i32, owner: i64, pos: V3, global: bool, ms: i64) -> anyhow::Result<Ball> {
    ensure!(pos.iter().all(|value| value.is_finite()), "invalid sovereignty entity position");
    let ty = sde.types.get(type_id).context("missing sovereignty entity SDE type")?;
    let radius = ty.radius.context("missing sovereignty entity SDE radius")?;
    let mass = ty.fit_attribute(infinity_core::consts::dogma::ATTR_MASS).context("missing sovereignty entity SDE mass")?;
    ensure!(radius.is_finite() && radius > 0.0 && (radius as f32).is_finite() && radius as f32 > 0.0
        && mass.is_finite() && mass > 0.0, "invalid sovereignty entity SDE geometry");
    Ok(Ball { id, type_id, owner_id: owner,
        corp_id: owner, alliance_id: -1, char_id: None,
        signature_radius: None, mode: MODE_RIGID, radius: radius as f32, mass, max_vel: 0.0, agility: 1.0,
        speed_fraction: 0.0, pos, vel: V3::default(), old_pos: pos, old_vel: V3::default(), segment_acceleration: None,
        goto: V3::default(), follow_id: 0, follow_range: 0.0, free: false, global,
        massive: true, interactive: false, warp: WarpState::default(), last_ms: ms, interpolation_anchor_ms: ms,
        effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0,
        slim: Vec::new() })
}
