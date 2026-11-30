//! GM preparation of accepted mission objectives using normal site and inventory mechanics.
//! The mission tracker consumes the same objective data as missionTrackerMgr.
//! Mission records remain in the game database until the player hands them in;
//! Site state remains transient, as for ordinary cleared sites. Branching interaction
//! missions require a player choice and are not supported by this command.
//! Actor effects run after database commit: a stopped actor can leave deposited
//! goods committed while the command reports failure.
//! Mission cargo deposits hold the market lock through transaction dispatch.
//! Existing goods in the delivery hangar, and in the active ship cargo while
//! docked there, count toward the requirement; each singleton item counts as
//! one regardless of its encoded quantity.
use super::*;
use crate::db::outbox::{Effect, Outbox};


/// Make accepted mission objectives ready for their normal agent hand-in.
pub(crate) async fn force_complete(c: &mut Client, agent: Option<i64>) -> Result<usize, CallError> {
    let missions = infinity_social::missions::gm::select(missions_of(c, agent).await?, agent.is_some())?;
    let goods = infinity_social::missions::gm::requirements(&missions, super::agent)?;
    let identity = infinity_service::identity::Identity::from_session(&c.session);
    let mut clears = Vec::new();
    for m in &missions {
        if m.kind == Kind::Kill {
            clears.push(sites::preflight_clear(c, m).await?);
        }
    }
    let db = c.db.clone();
    let sde = c.sde.clone();
    let _market = infinity_economy::market::lock().await;
    let client = &mut *c;
    infinity_social::missions::gm::satisfy_goods(&db, &sde, identity, goods, clears,
        move |(), outbox: Outbox<(i64, i64)>| {
            async move {
                let world = client.world.clone();
                let mut actor_error = None;
                for entry in outbox.into_entries() {
                    match entry {
                        Effect::Operation((agent_id, system)) => {
                            if let Err(error) = sites::force_clear(client, agent_id, system).await {
                                if actor_error.is_none() { actor_error = Some(error); }
                            }
                        }
                        Effect::Notification(notification) => notification.dispatch(&world, Some(&mut *client))?,
                    }
                }
                if let Some(error) = actor_error { return Err(error); }
                Ok(())
            }
        },
    ).await?;
    let mut updates = Vec::new();
    for m in &missions {
        let info = mission_tracker_mgr::tracker_current(c, m).await
            .map(mission_tracker_mgr::strings).unwrap_or(Value::None);
        updates.push(Value::dict([("agentID", Value::Int(m.agent_id)), ("info", info)]));
    }
    if !updates.is_empty() { c.notify("OnMissionsUpdated", vec![Value::list(updates)]); }
    Ok(missions.len())
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
