//! Industry job calculations and lifecycle for the client industry package.
//! Uses blueprint SDE data and game jobs, items and authorized wallets.
//! Job durations include the configured industry time multiplier; NPC fees use the published
//! facility policy and submitted cost and facility-tax quotes are checked before settlement.
//! Installed deadlines persist in game.jobs and become ready before explicit delivery.
//! Structures and reactions are unsupported; legacy displaced blueprints require repair.
//! Manufacturing install and explicit delivery journal facts with their job mutations;
//! product quantities come from SDE activities, and ready jobs await delivery.
//! The original, its custody ancestry and every material source are locked once
//! before install and before delivery; a pending vote-case reservation refuses
//! install, while an enacted corporation lock admits only the owner's in-place
//! manufacturing, research and copying.

use infinity_core::time::filetime_now;
use super::*;

pub(super) async fn install(c: &mut Client, request: &Value) -> CallResult {
    let db = c.db.clone();
    let me = c.session.int("charid").unwrap_or(0);
    let input = infinity_economy::industry::mechanics::Installation::parse(request)?;
    let (activity_id, runs) = (input.activity_id, input.runs);
    let _trading = lock().await;
    let locked_corp = infinity_economy::industry::mechanics::capture_corporation(&db, me).await?;
    let here = c.session.int("solarsystemid2").unwrap_or(0);
    let ship = c.session.int("shipid").unwrap_or(0);
    let facts = (c.session.int("shipid").filter(|id| *id > 0), c.session.int("solarsystemid2").filter(|id| *id > 0), c.session.int("stationid").filter(|id| *id > 0));
    let fit = Arc::new(if let Some(system) = c.session.int("solarsystemid") {
        crate::services::fit::Fit::load_in_space(&db, &c.world, system, me, ship).await?
    } else { crate::services::fit::Fit::load(&db, c.sde.clone(), me, ship).await? });
    let sde = Arc::clone(&c.sde);
    let input = Arc::new(input);
    let now = filetime_now();
    let j = db.transaction(
        |tx, outbox: &mut Outbox| {
            let input = input.clone();
            let fit = fit.clone();
            let sde = sde.clone();
            Box::pin(async move { infinity_economy::industry::mechanics::install_in::<super::runtime::Runtime, _>(tx, outbox, &sde, &fit.dogma, &input, me, locked_corp, here, facts, now).await })
        },
        |j, outbox| async move { let result = dispatch_client(j, outbox, c); crate::scheduler::wake(); result },
    ).await?;
    info!(target: "infinity_server::services::industry::mechanics", "industry: {me} installed job {} (activity {activity_id}, {runs} runs of {}) at {} for {} ISK, {}s", j.id, j.blueprint_type, j.facility, j.cost, j.time);
    Ok(Value::Int(j.id))
}
pub(super) async fn complete(c: &mut Client, id: i64) -> Result<(), CallError> {
    let db = c.db.clone();
    let me = c.session.int("charid").unwrap_or(0);
    let _trading = lock().await;
    let locked_corp = infinity_economy::industry::mechanics::capture_corporation(&db, me).await?;
    let j = infinity_economy::industry::mechanics::completion_preview(&db, me, id).await?;
    let successful = infinity_economy::industry::mechanics::successful_runs(&j, rand01);
    let completed = filetime_now();
    let fact_ship = c.session.int("shipid").filter(|id| *id > 0);
    let fact_system = c.session.int("solarsystemid2").filter(|id| *id > 0);
    let fact_station = c.session.int("stationid").filter(|id| *id > 0);
    let sde = Arc::clone(&c.sde);
    let delivered = db.transaction(
        |tx, outbox: &mut Outbox| {
            let expected = j.clone();
            let sde = Arc::clone(&sde);
            Box::pin(async move {
                infinity_economy::industry::mechanics::complete_in::<super::runtime::Runtime, _>(tx, outbox, &sde, &expected, me, locked_corp, successful, completed, (fact_ship, fact_system, fact_station)).await
            })
        },
        |j, outbox| async move { dispatch_client(j, outbox, c) },
    ).await?;
    info!(target: "infinity_server::services::industry::mechanics", "industry: job {} delivered ({}/{} runs)", delivered.id, delivered.successful_runs.unwrap_or(0), delivered.runs);
    Ok(())
}
