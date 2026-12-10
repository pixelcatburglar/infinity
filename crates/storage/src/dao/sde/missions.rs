//! Startup projections of mission, research-agent and epic-arc data for agent services.
//! The client consumes journal messages via `evemissions.common.epic_arcs_data`.
//! Native mission, epic-arc and research projections exclude runtime state.

use crate::Executor;
use infinity_sde::missions::{Mission, ArcStep, JournalMessage};
use tokio_postgres::Row;

pub mod research;

fn mission_from_row(row: &Row) -> Mission {
    Mission {
        mission_id: row.get("mission_id"), name_id: row.get("name_id"), has_name: row.get("has_name"),
        template: row.get("template"), dungeon_id: row.get("dungeon_id"), faction_id: row.get("faction_id"),
        cargo_type: row.get("cargo_type"), cargo_qty: row.get("cargo_qty"), reward_type: row.get("reward_type"),
        reward_quantity: row.get("reward_quantity"), reward_lp: row.get("reward_lp"), messages: Default::default(),
        bonus_isk: row.get("bonus_isk"), bonus_minutes: row.get("bonus_minutes"),
    }
}
fn journal_message_from_row(row: &Row) -> JournalMessage {
    JournalMessage { key: row.get("key"), mission_id: row.get("mission_id"), message_id: row.get("message_id") }
}
fn arc_step_from_row(row: &Row) -> ArcStep {
    let next: String = row.get("next_missions");
    ArcStep::from_parts(row.get("mission_id"), row.get("arc"), row.get("faction_id"), row.get("agent"), &next, row.get("fail"))
}
pub async fn missions(ex: &(impl Executor + ?Sized)) -> Result<Vec<Mission>, crate::Error> {
    Ok(ex.query("SELECT key::int AS mission_id, (data->>'nameID')::bigint AS name_id, data ? 'nameID' AS has_name,
        data->>'contentTemplate' AS template, (data->'killMission'->>'dungeonID')::int AS dungeon_id,
        (data->>'factionID')::bigint AS faction_id, (data->'courierMission'->>'objectiveTypeID')::int AS cargo_type,
        (data->'courierMission'->>'objectiveQuantity')::int AS cargo_qty,
        (data->'missionRewards'->'reward'->>'rewardTypeID')::int AS reward_type,
        (data->'missionRewards'->'reward'->>'rewardQuantity')::bigint AS reward_quantity,
        CASE WHEN (data->'missionRewards'->'bonusReward'->>'rewardTypeID')::int = $1
            THEN COALESCE((data->'missionRewards'->'bonusReward'->>'rewardQuantity')::bigint, 0) ELSE 0 END AS bonus_isk,
        COALESCE((data->'missionRewards'->>'bonusTimeInterval')::bigint, 0) AS bonus_minutes,
        (data->>'fixedLpRewardOmega')::bigint AS reward_lp FROM sde_native.missions ORDER BY key::int", &[&(infinity_core::consts::TYPE_CREDITS as i32)]).await?.iter().map(mission_from_row).collect())
}
pub async fn messages(ex: &(impl Executor + ?Sized)) -> Result<Vec<JournalMessage>, crate::Error> {
    Ok(ex.query("SELECT m.key::int AS mission_id, k AS key, (m.data->'messages'->>k)::bigint AS message_id
        FROM sde_native.missions m, jsonb_object_keys(m.data->'messages') k", &[]).await?.iter().map(journal_message_from_row).collect())
}
pub async fn steps(ex: &(impl Executor + ?Sized)) -> Result<Vec<ArcStep>, crate::Error> {
    Ok(ex.query("SELECT e.key::bigint AS arc, m.key::int AS mission_id, COALESCE((m.value->>'agentID')::bigint, 0) AS agent,
        (e.data->>'factionID')::bigint AS faction_id,
        COALESCE(m.value->'nextMissions', '[]'::jsonb)::text AS next_missions, (m.value->>'failMissionID')::int AS fail
        FROM sde_native.epicarcs e, jsonb_each(e.data->'missions') m ORDER BY m.key::int", &[]).await?.iter().map(arc_step_from_row).collect())
}
