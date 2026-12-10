//! Personal deployment, private gateway reads and conserved den cargo in a real
//! database/system-actor scene. Shares the existing sovereignty fixture and its
//! teardown. Calendar-kernel checks use explicit historical timestamps, not
//! rewritten live rows. Tactical consumers use complete saved worlds and paid combat.
#[path="capture_tests.rs"]
mod capture;
#[path="mto_capture_tests.rs"]
mod mto_capture;
#[path="tests/mto.rs"]
pub(super) mod mto;
#[path="tests/initial.rs"]
mod initial;
#[path="tests/flow.rs"]
mod flow;
#[path="tests/calendar.rs"]
mod calendar;
#[path="tests/combat.rs"]
mod combat;
#[path="tests/session.rs"]
mod session;
#[path="tests/phases.rs"]
mod phases;
use super::{fixture::{Fixture,Ids},native,skyhook_fixture};
use crate::services::mercenary_dens::{self as service,model::Resources};

fn resources(f:&Fixture)->Resources {
    Resources {db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()}
}

static ORDINARY_ACCOUNT:std::sync::OnceLock<i64>=std::sync::OnceLock::new();
static HISTORICAL_ITEM:std::sync::OnceLock<i64>=std::sync::OnceLock::new();

/// After the runtime stops, remove den dependents before shared item teardown.
pub(super) async fn cleanup_fixture(ids:Ids)->anyhow::Result<()> {
    if ids.account==0 {return Ok(());}
    let ordinary=ORDINARY_ACCOUNT.get().copied();
    let historical=HISTORICAL_ITEM.get().copied();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await?;
    db.transaction(|tx,_:&mut ()|Box::pin(async move {
        mto::cleanup(tx,&ids.characters).await?;
        tx.execute("DELETE FROM game.jobs WHERE kind='mercenary_den.deadline' AND ((payload::jsonb->>'item')::bigint IN (SELECT item_id FROM game.mercenary_dens WHERE owner_id=ANY($1)) OR (payload::jsonb->>'item')::bigint=$2)",
            &[&&ids.characters[..],&historical]).await?;
        tx.execute("DELETE FROM game.mercenary_dens WHERE owner_id=ANY($1)",&[&&ids.characters[..]]).await?;
        if let Some(item)=historical {
            let reports=tx.query("SELECT kill_id FROM game.killmails WHERE victim_item_id=$1 AND victim_id=$2",
                &[&item,&ids.characters[0]]).await?;
            for report in reports {
                infinity_storage::dao::killmails::testing::delete_for_source(tx,item,report.get("kill_id")).await?;
            }
            if let Some(debris)=infinity_storage::dao::items::persistent_debris::by_source(tx,item).await? {
                crate::scheduler::cancel(tx,&crate::services::inventory::persistent_debris::job_id(debris.root)).await?;
                infinity_storage::dao::items::inventory::delete(tx,debris.root).await?;
            }
        }
        if let Some(ordinary)=ordinary {
            tx.execute("UPDATE game.characters SET user_id=$3 WHERE character_id=$1 AND user_id=$2",
                &[&ids.characters[1],&ordinary,&ids.account]).await?;
            tx.execute("DELETE FROM game.accounts WHERE user_id=$1 AND NOT EXISTS(SELECT 1 FROM game.characters WHERE user_id=$1)",&[&ordinary]).await?;
        }
        Ok::<_,infinity_storage::Error>(())
    }),|(),()|async {Ok(())}).await?;
    Ok(())
}

#[test]
#[ignore="legacy 600-second activation evidence; do not rerun the combined marathon"]
fn personal_drop_private_queries_workforce_extract_and_combat() {
    super::run_scenario_options(|f|Box::pin(flow::run(f)),
        std::time::Duration::from_secs(3600),false,super::Scenario::MercenaryDens);
}

#[test]
#[ignore="dedicated initialized SDE/content database; child invoked by den player flow only"]
fn destroyed_den_restart_does_not_duplicate_loot_or_notifications() {
    let runtime=tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(combat::restart());
}

#[test]
#[ignore="dedicated initialized SDE/content database; independent short repair/production/loss phase"]
fn historical_repair_production_extract_and_restart() {
    super::run_scenario_options(|f|Box::pin(phases::repair_and_loss(f)),
        std::time::Duration::from_secs(180),false,super::Scenario::MercenaryDens);
}

#[test]
#[ignore="dedicated initialized SDE/content database; saved damaged phase, not a full-HP siege"]
fn paid_reinforcement_notices_and_recovery() {
    super::run_scenario_options(|f|Box::pin(phases::reinforcement(f)),
        std::time::Duration::from_secs(240),false,super::Scenario::MercenaryDens);
}

#[test]
#[ignore="dedicated initialized database; child invoked only by the short paid reinforcement phase"]
fn reinforced_den_restart_preserves_calendar() {
    let runtime=tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(phases::restart());
}

#[test]
#[ignore="dedicated initialized SDE/content database; immediate real reads, GM, Seneschal and fresh Drop captures"]
fn completed_phase_queries_gm_seneschal_and_fresh_drop() {
    super::run_scenario_options(|f|Box::pin(flow::quick_phase(f)),
        std::time::Duration::from_secs(55),false,super::Scenario::MercenaryDens);
}
