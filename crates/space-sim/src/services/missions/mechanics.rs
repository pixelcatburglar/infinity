//! Real mission fit, encounter and client-dispatch adapters.
//! All mission persistence and reward settlement live in infinity-social.
use super::*;
use crate::{db::outbox::{Effect, Outbox}, services::fit::Fit};
use infinity_service::identity::Identity;
use infinity_social::missions::mechanics as business;
use infinity_social::standings;

pub(super) async fn missions_of(c: &Client, agent_id: Option<i64>) -> Result<Vec<Mission>, CallError> {
    business::missions_of(&c.db, &c.sde, c.session.int("charid").unwrap_or(0), agent_id).await
}
pub(super) async fn mission_with(c: &Client, agent_id: i64) -> Result<Option<Mission>, CallError> {
    business::mission_with(&c.db, &c.sde, c.session.int("charid").unwrap_or(0), agent_id).await
}
fn mission_site_position(c: &Client, system: i64) -> V3 {
    let (base, radius) = super::site_position(&c.sde, system).unwrap_or(([0.0; 3], 0.0));
    super::off_surface(base, radius, infinity_config::game().missions.site_distance_m)
}
pub(super) async fn offer(c: &Client, agent: &Agent, fit: &infinity_dogma::Evaluator, at: i64) -> Result<(), CallError> {
    let me = c.session.int("charid").unwrap_or(0);
    let quote = business::reward_quote(fit, agent.division_id, business::rewards(agent.level))?;
    let position = mission_site_position(c, agent.system_id);
    let roll = rand01();
    let sde = c.sde.clone();
    let agent = *agent;
    let user = c.login.user_id;
    c.db.transaction(|tx, outbox: &mut Outbox| {
        let sde = sde.clone();
        Box::pin(async move {
            business::offer(tx, outbox, &sde, me, user, &agent,
                || Ok(quote), at, || position, || roll).await
        })
    }, |(), outbox| std::future::ready(crate::db::outbox::dispatch_world((), outbox, &c.world))).await
}
pub(super) async fn is_arc_agent(c: &Client, agent_id: i64) -> Result<bool, CallError> {
    business::is_arc_agent(&c.sde, agent_id).await
}
pub(super) async fn next_arc_step(c: &Client, agent_id: i64) -> Result<Option<i32>, CallError> {
    business::next_arc_step(&c.db, &c.sde, c.session.int("charid").unwrap_or(0), agent_id).await
}
pub(super) async fn offer_arc(c: &Client, agent: &Agent, mission_id: i32, fit: &infinity_dogma::Evaluator, at: i64) -> Result<(), CallError> {
    let me = c.session.int("charid").unwrap_or(0);
    let Some(quote) = business::arc_reward_quote(&c.sde, fit, agent.division_id, mission_id)? else { return Ok(()) };
    let position = mission_site_position(c, agent.system_id);
    let sde = c.sde.clone();
    let agent = *agent;
    let user = c.login.user_id;
    c.db.transaction(|tx, outbox: &mut Outbox| {
        let sde = sde.clone();
        Box::pin(async move {
            business::offer_arc(tx, outbox, &sde, me, user, &agent, mission_id, quote, at, || position).await
        })
    }, |(), outbox| std::future::ready(crate::db::outbox::dispatch_world((), outbox, &c.world))).await
}
pub(super) async fn epic_arc_status(c: &Client) -> CallResult {
    business::epic_arc_status(&c.db, &c.sde, c.session.int("charid").unwrap_or(0)).await
}
pub(super) async fn ready(c: &Client, m: &Mission, agent: &Agent) -> Result<bool, CallError> {
    let done = if business::encounter_required(m, agent) { objective_done(c, m).await } else { false };
    business::ready(&c.db, &c.sde, Identity::from_session(&c.session), m, agent, done).await
}
pub(super) async fn finish(c: &mut Client, m: &Mission, agent: &Agent, choice: Option<usize>) -> Result<(), CallError> {
    let me = c.session.int("charid").unwrap_or(0);
    let db = c.db.clone();
    let sde = c.sde.clone();
    let identity = Identity::from_session(&c.session);
    let gain_db = &db;
    let gain_sde = &sde;
    let issuer = super::agent(m.agent_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing mission agent {}", m.agent_id)))?;
    business::finish(&db, &sde, identity, m, agent, issuer, choice,
        |stamp| async move { Ok(standings::mutation::mission_gain_multiplier(&Fit::load_character_at(gain_db, gain_sde.clone(), me, stamp).await?.dogma)) },
        |(), outbox: Outbox<()>| std::future::ready(dispatch_mission_outbox(c, me, m.agent_id, outbox)),
    ).await?;
    info!(target: "infinity_server::services::missions::mechanics", user = c.login.user_id, "agent {}: mission {} completed at {}, {} ISK", m.agent_id, m.mission_id, agent.id, m.reward_isk);
    Ok(())
}
pub(super) async fn remove(c: &Client, agent_id: i64) -> Result<(), CallError> {
    let me = c.session.int("charid").unwrap_or(0);
    business::remove_offer(&c.db, me, agent_id).await?;
    despawn(c, me, agent_id);
    Ok(())
}
fn dispatch_mission_outbox(c: &mut Client, me: i64, agent_id: i64, outbox: Outbox<()>) -> Result<(), CallError> {
    let world = c.world.clone();
    for entry in outbox.into_entries() {
        match entry {
            Effect::Notification(notification) => notification.dispatch(&world, Some(&mut *c))?,
            Effect::Operation(()) => despawn(c, me, agent_id),
        }
    }
    Ok(())
}
pub(super) async fn end_mission(c: &mut Client, mission: &Mission, agent: &Agent, quit: bool) -> Result<(), CallError> {
    let me = c.session.int("charid").unwrap_or(0);
    let db = c.db.clone();
    let sde = c.sde.clone();
    business::end_mission(&db, &sde, me, mission, agent, quit,
        |(), outbox: Outbox<()>| std::future::ready(dispatch_mission_outbox(c, me, agent.id, outbox))).await
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
