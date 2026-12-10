//! Independent full-template tactical consumers and the retained lifecycle scene.
//! Each exact owns a dedicated database/process and the shared sovereignty
//! fixture teardown. Every full-health room, gate, wave and death runs through
//! production movement/combat; no future-wave damage is seeded.
#[path = "mto/initial.rs"]
mod initial;
#[path = "mto/events.rs"]
mod events;
#[path = "mto/navigation.rs"]
mod navigation;
#[path = "mto/lifecycle.rs"]
mod lifecycle;
#[path = "mto/combat.rs"]
mod combat;
#[path = "mto/recovery.rs"]
mod recovery;
#[path = "mto/loadout.rs"]
pub(in crate::services::sovereignty::tests::integration) mod loadout;
use super::Fixture;

#[test]
#[ignore = "dedicated initialized content database and unique MTO capture/fixture receipts; run alone"]
fn mto_lifecycle_gateway_expiry_safe_exit() {
    super::super::run_scenario_options(|f| Box::pin(lifecycle::run(f)),
        std::time::Duration::from_secs(180), false, super::super::Scenario::MercenaryDens);
}

#[test]
#[ignore = "dedicated initialized content database; full template 12356 real Start and paid combat; run alone"]
fn mto_template_12356_paid_rooms_and_owner_reward() {
    super::super::run_scenario_options(|f|Box::pin(combat::run_template(f,0,"combat12356",(95,15,30000),[5,-15,0])),
        std::time::Duration::from_secs(480),false,super::super::Scenario::MercenaryTactical);
}

#[test]
#[ignore = "dedicated initialized content database; full template 12367 real Start and 350 bonus; run alone"]
fn mto_template_12367_paid_rooms_and_overflow_bonus() {
    super::super::run_scenario_options(|f|Box::pin(combat::run_template(f,1,"combat12367",(100,0,30000),[0,0,350])),
        std::time::Duration::from_secs(480),false,super::super::Scenario::MercenaryTactical);
}

#[test]
#[ignore = "dedicated initialized content database; full template 12369 real Start and paid combat; run alone"]
fn mto_template_12369_paid_rooms_and_owner_reward() {
    super::super::run_scenario_options(|f|Box::pin(combat::run_template(f,3,"combat12369",(0,100,0),[10,-20,0])),
        std::time::Duration::from_secs(480),false,super::super::Scenario::MercenaryTactical);
}

#[test]
#[ignore = "dedicated initialized content database; template 12368 paid death and fresh-process continuation; run alone"]
fn mto_template_12368_cold_recovery_preserves_instance_and_assets() {
    super::super::run_scenario_options(|f|Box::pin(recovery::run(f)),
        std::time::Duration::from_secs(780),false,super::super::Scenario::MercenaryTactical);
}

#[test]
#[ignore = "child of MTO cold recovery only; requires the parent-owned committed snapshot"]
fn mto_cold_recovery_child() {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(recovery::child());
}

/// Runtime has stopped before this exact-ID teardown is called.
pub(super) async fn cleanup(ex: &(impl infinity_storage::Executor + ?Sized), owners: &[i64]) -> Result<(), infinity_storage::Error> {
    let rows = ex.query("SELECT site_id FROM game.dungeon_instances WHERE owner_id=ANY($1)", &[&owners]).await?;
    for row in rows {
        let site: i64 = row.get("site_id");
        for member in infinity_storage::dao::dungeon_instances::members(ex, site).await? {
            if let Some(debris) = infinity_storage::dao::items::persistent_debris::by_source(ex, member.npc_id).await? {
                crate::scheduler::cancel(ex, &crate::services::inventory::persistent_debris::job_id(debris.root)).await?;
                infinity_storage::dao::items::inventory::delete(ex, debris.root).await?;
            }
        }
        ex.execute("DELETE FROM game.dungeon_instance_members WHERE site_id=$1", &[&site]).await?;
        ex.execute("DELETE FROM game.dungeon_instance_waves WHERE site_id=$1", &[&site]).await?;
        ex.execute("DELETE FROM game.dungeon_instances WHERE site_id=$1", &[&site]).await?;
        infinity_storage::dao::exploration::delete_site(ex, site).await?;
    }
    ex.execute("DELETE FROM game.jobs WHERE kind='mercenary_den.activities' AND (payload::jsonb->>'den')::bigint IN (SELECT item_id FROM game.mercenary_dens WHERE owner_id=ANY($1))", &[&owners]).await?;
    ex.execute("DELETE FROM game.mercenary_den_activities WHERE owner_id=ANY($1)", &[&owners]).await?;
    ex.execute("DELETE FROM game.mercenary_den_activity_clocks WHERE den_id IN (SELECT item_id FROM game.mercenary_dens WHERE owner_id=ANY($1))", &[&owners]).await?;
    Ok(())
}
