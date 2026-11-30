//! Locked reconciliation of a player loss whose settlement transaction left
//! an ambiguous outcome: the actor still shows the ship dying with the same
//! token and generation. The proof reads the original recovery source, the
//! durable `LossSettled` progress source, the killmail row and the victim's
//! current selection, then either republishes the verified committed outcome
//! or restores the proved rollback inside the actor. Inconclusive evidence
//! stays an error: the ship keeps its dying phase for the next proof instead
//! of guessing live or dead.
use super::*;

pub(super) async fn reconcile_locked(
    db: &Db, world: &World, system: i64, snapshot: &crate::space::combat::FirstLethalSnapshot,
) -> Result<(), CallError> {
    use infinity_storage::dao::items::loading::{load_items, ItemQuery};
    let ship = snapshot.item_id;
    let (token, generation) = (snapshot.token, snapshot.generation);
    let pending = world.with(system, move |s| s.player_loss_context(ship, token, generation)).await
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss actor unavailable")))?;
    let frozen = pending.as_ref().and_then(|context| infinity_core::poison::lock_or_exit(context.recovery_source.lock()).clone())
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss source unavailable")))?;
    let (physical_committed, original_live) = if snapshot.is_drone {
        recovery::recovery_proof(db, &frozen).await?
    } else {
        let context = pending.as_ref().ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss context unavailable")))?;
        let expected = infinity_core::poison::lock_or_exit(context.expected_physical.lock()).clone();
        let stored = infinity_storage::dao::killmails::loss::of_source(db, ship).await.map_err(db_err)?;
        match stored {
            Some(row) if row.outcome.is_some() && row.outcome == expected => {
                if row.outcome.as_ref().is_some_and(|outcome| outcome.recovery_group.is_some())
                    && !recovery::recovery_proof(db, &frozen).await?.0 {
                    return Err(CallError::Internal(anyhow::anyhow!("loss recovery custody changed")));
                }
                world.converge_loss_debris(ship).await.map_err(db_err)?;
                (true, false)
            }
            Some(_) => return Err(CallError::Internal(anyhow::anyhow!("loss outcome collision"))),
            None => {
                let xid = infinity_core::poison::lock_or_exit(context.attempt.lock()).clone()
                    .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss attempt unavailable")))?;
                if infinity_storage::dao::transaction_attempt::status_in(db, &xid).await.map_err(db_err)?
                    != infinity_storage::dao::transaction_attempt::AttemptStatus::Aborted {
                    return Err(CallError::Internal(anyhow::anyhow!("loss attempt unresolved")));
                }
                let (_, original_live) = recovery::recovery_proof(db, &frozen).await?;
                (false, original_live)
            }
        }
    };
    if let Some(identity) = facts::loss_identity(system, snapshot) {
        let char_id = identity.char_id;
        let source = db.transaction(
            |tx, _outbox: &mut Outbox| Box::pin(async move {
                infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
                infinity_storage::dao::items::ship::lock_reload_ship(tx, ship).await.map_err(db_err)?;
                let key = crate::db::outbox::SourceKey::canonical("LossSettled", ship, 0);
                crate::dao::progress::source(tx, "business", key.as_str()).await.map_err(db_err)
            }),
            |source, _outbox| async move { Ok(source) },
        ).await?;
        let candidate = pending.as_ref().and_then(|context| infinity_core::poison::lock_or_exit(context.prepared.lock()).clone());
        let committed = if let Some(source) = source {
            let prepared = candidate.as_ref().ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing prepared loss receipt")))?;
            let context = pending.as_ref().ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing loss plan")))?;
            if !infinity_core::poison::lock_or_exit(context.killmarks.lock()).valid_receipt(&prepared.killmark) {
                return Err(CallError::Internal(anyhow::anyhow!("invalid killmark receipt")));
            }
            let (occurred_at, context) = crate::lua::events::combat::metadata(&prepared.event)
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid prepared loss receipt")))?;
            let stored_context: serde_json::Value = serde_json::from_str(&source.context).map_err(|e| CallError::Internal(e.into()))?;
            let expected_context = serde_json::to_value(context).map_err(|e| CallError::Internal(e.into()))?;
            if source.event != prepared.event || source.occurred_at != occurred_at || stored_context != expected_context
                || source.origin != context.origin.as_str() || source.ordinal != 0 || source.subject_character_id != Some(char_id) {
                return Err(CallError::Internal(anyhow::anyhow!("loss source collision")));
            }
            true
        } else { false };
        let victim_current = infinity_storage::dao::combat::victim_current(db, identity.char_id, ship, system).await.map_err(db_err)?;
        let killed = infinity_storage::dao::killmails::victim_exists(db, ship).await.map_err(db_err)?;
        let selected = infinity_storage::dao::characters::selection::ship_id(db, identity.char_id).await.map_err(db_err)?;
        if !committed && !killed && original_live && selected == Some(ship) && victim_current {
            if let Some(frame) = pending.as_ref().and_then(|p| p.checkpoint.as_ref()) {
                if !frame.is_committed(db).await.map_err(db_err)? {
                    for captured in frame.events() {
                        let key = crate::db::outbox::SourceKey::canonical(captured.event.kind(), captured.identity, captured.ordinal);
                        if crate::dao::progress::source(db, "business", key.as_str()).await.map_err(db_err)?.is_some() {
                            return Err(CallError::Internal(anyhow::anyhow!("partial loss checkpoint")));
                        }
                    }
                }
            }
            let (token, generation) = (snapshot.token, snapshot.generation);
            let restored = world.with(system, move |s| s.restore_known_rollback(ship, token, generation))
                .await.ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable during rollback")))?;
            if !restored { return Err(CallError::Internal(anyhow::anyhow!("loss rollback fence unavailable"))); }
            if let Some(context) = pending.as_ref() { *infinity_core::poison::lock_or_exit(context.prepared.lock()) = None; }
            return Ok(());
        }
        if committed && killed && physical_committed && !victim_current && selected != Some(ship) {
            if let Some(frame) = pending.as_ref().and_then(|p| p.checkpoint.as_ref()) {
                let proof = db.transaction(|tx, _: &mut ()| {
                    let frame = frame.clone();
                    Box::pin(async move {
                        if !frame.is_committed(tx).await.map_err(db_err)? {
                            return Err(CallError::Internal(anyhow::anyhow!("committed loss missing checkpoint facts")));
                        }
                        frame.verified_checkpoint(tx).await.map_err(db_err)
                    })
                }, |proof, ()| async move { Ok(proof) }).await?;
                let frame = frame.clone();
                world.with(system, move |s| frame.acknowledge(s, &proof)).await
                    .ok_or_else(|| CallError::Internal(anyhow::anyhow!("loss actor unavailable")))?;
            }
            crate::services::ship::killmarks::refresh(db, world, &candidate.as_ref().expect("committed receipt checked").killmark).await?;
            let expected_session = snapshot.expected_online_session.as_ref().map(|session| session.session_id);
            let current_session = world.online_session(identity.char_id).map(|session| session.session_id);
            if expected_session != current_session {
                retire_loss(world, system, snapshot).await?;
                return Ok(());
            }
            let replacement_ship = selected.ok_or_else(|| CallError::Internal(anyhow::anyhow!("lost pilot has no selected ship")))?;
            let selected_items = load_items(db, ItemQuery::Id(replacement_ship)).await.map_err(db_err)?;
            let item = selected_items.first().ok_or_else(|| CallError::Internal(anyhow::anyhow!("selected ship unavailable")))?;
            if item.owner_id != identity.char_id {
                return Err(CallError::Internal(anyhow::anyhow!("selected ship owner changed")));
            }
            let locations = infinity_storage::dao::characters::routing::fleet_member_locations(db, &[identity.char_id]).await.map_err(db_err)?;
            let location = locations.first().ok_or_else(|| CallError::Internal(anyhow::anyhow!("selected character location unavailable")))?;
            let mut position = snapshot.position;
            let home = if location.station_id.is_none() && location.solar_system_id == Some(system) && item.location_id == system {
                let selected_space = infinity_storage::dao::characters::selection::space_ship(db, identity.char_id).await.map_err(db_err)?
                    .filter(|selected| selected.item_id == replacement_ship)
                    .ok_or_else(|| CallError::Internal(anyhow::anyhow!("selected space ship unavailable")))?;
                position = [selected_space.x, selected_space.y, selected_space.z].map(|v| v.unwrap_or(f64::NAN));
                if !position.iter().all(|v| v.is_finite()) {
                    return Err(CallError::Internal(anyhow::anyhow!("selected ship position unavailable")));
                }
                None
            } else {
                if location.station_id != Some(item.location_id) {
                    return Err(CallError::Internal(anyhow::anyhow!("selected character location changed")));
                }
                let station = world.sde().map.station(item.location_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("selected ship location unavailable")))?;
                Some((station.station_id, station.solar_system_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("station system unavailable")))?, station.constellation_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("station constellation unavailable")))?, station.region_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("station region unavailable")))?))
            };
            let prepared = &candidate.as_ref().expect("committed receipt checked").outcome;
            let body = candidate.as_ref().expect("committed receipt checked").body;
            if prepared.replacement_ship != replacement_ship || prepared.home_projection() != home || prepared.position != position {
                return Err(CallError::Internal(anyhow::anyhow!("committed loss outcome changed")));
            }
            if let crate::services::ship::loss::LossDestination::Fleet(expected) = &prepared.destination {
                let actual = infinity_storage::dao::characters::clones::current_arrival(db, identity.char_id).await.map_err(db_err)?;
                if !actual.as_ref().is_some_and(|row| row.character_id == expected.character_id
                    && row.capsule_id == expected.capsule_id && row.source_capsule_id == expected.source_capsule_id
                    && row.carrier_ship_id == expected.carrier_ship_id && row.solar_system_id == expected.solar_system_id
                    && row.created_at == expected.created_at && row.x == expected.x && row.y == expected.y && row.z == expected.z
                    && row.kind == expected.kind) {
                    return Err(CallError::Internal(anyhow::anyhow!("committed recloner arrival changed")));
                }
            }
            let outcome = prepared.clone();
            if !publish_loss(&identity, db, world, world.sde(), outcome.clone(), snapshot.token, snapshot.generation, snapshot.expected_online_session.clone()).await? {
                retire_loss(world, system, snapshot).await?;
                return Ok(());
            }
            forget_target(world, ship);
            reset_pilot(world, identity.char_id, Some((system, ship)));
            let mut args = vec![Value::Int(ship), Value::Float(outcome.position[0]), Value::Float(outcome.position[1]), Value::Float(outcome.position[2]), Value::Int(outcome.replacement_ship)];
            if let Some((a, b, c, d)) = outcome.home_projection() { args.extend([Value::Int(a), Value::Int(b), Value::Int(c), Value::Int(d)]); }
            else if matches!(outcome.destination, crate::services::ship::loss::LossDestination::Fleet(_)) { args.push(Value::Bool(true)); }
            world.notify_pilot(identity.char_id, "__ship_destroyed", args);
            // A verified body loss replays its refresh categories after the
            // session: the clone-destruction and changed-class notices, then the
            // forced skill refresh and brain recompile that reread them from the
            // database. No settlement, deletion or training work repeats.
            if let Some(body) = body {
                world.notify_pilot(identity.char_id, "OnCloneDestruction", vec![]);
                if body.implants_changed { world.notify_pilot(identity.char_id, "OnServerImplantsChanged", vec![]); }
                if body.boosters_changed { world.notify_pilot(identity.char_id, "OnServerBoostersChanged", vec![]); }
                world.notify_pilot(identity.char_id, "OnSkillForcedRefresh", vec![]);
                world.notify_pilot(identity.char_id, crate::client::BRAIN_REFRESH, vec![]);
            }
            if let Some(context) = pending.as_ref() {
                let new = context.new_condition;
                let old = snapshot.condition.now;
                let max = snapshot.condition.stats.max;
                let changes = health_changes(identity.char_id, ship,
                    [new[0], max[1] - new[1], max[2] - new[2]],
                    [old[0], max[1] - old[1], max[2] - old[2]]);
                world.notify_pilot(identity.char_id, "OnModuleAttributeChanges", vec![Value::List(changes)]);
            }
            return Ok(());
        }
    } else {
        if physical_committed {
            retire_loss(world, system, snapshot).await?;
            return Ok(());
        } else if original_live {
            let (token, generation) = (snapshot.token, snapshot.generation);
            let restored = world.with(system, move |s| s.restore_known_rollback(ship, token, generation)).await
                .ok_or_else(|| CallError::Internal(anyhow::anyhow!("combat actor unavailable during rollback")))?;
            if !restored { return Err(CallError::Internal(anyhow::anyhow!("loss rollback fence unavailable"))); }
        return Ok(());
        }
    }
    Err(CallError::Internal(anyhow::anyhow!("combat loss state is inconclusive")))
}
