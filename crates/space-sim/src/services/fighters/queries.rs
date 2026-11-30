//! Read-only carrier fighter snapshot for the exact client tuple.
//! `(fightersInTubes, fightersInSpace, abilityStates)`. Classification follows
//! the real item location: an origin-system, flag-0 item is in space;
//! every other item bound to this hull's tube exists in a tube, including
//! LOADING/UNLOADING and a landing whose placement has not committed.

use std::sync::Arc;

use marshal::Value;

use infinity_storage::dao::fighters::{self, abilities, members};
use infinity_storage::dao::items::loading::ItemQuery;
use crate::db::Db;
use infinity_sde::Sde;
use infinity_service::call::{CallError, db_err};
use infinity_service::identity::Identity;
use infinity_service::items::load_items;
use crate::space::fighters::resources::{Cooldown, MemberSlot, MemberSlots};
use crate::space::fighters::tubes::{LAUNCHING, LANDING, LOADING, RECALLING, REFUELLING, UNLOADING};
use crate::space::World;

use super::{admission, Busy, wire};

/// Quote slot two on the selected hull using the same rule as tube service.
pub(crate) async fn rearm_quote(identity: &Identity, db: &Db, sde: &Arc<Sde>, ship_type: i64, fighter_type: i64, pin: &crate::lua::content::PinnedPolicy) -> Result<Value, CallError> {
    let refuse = || infinity_service::call::notify_error(infinity_core::messages::fighters::UNAVAILABLE);
    let hull = admission::selected_hull(db, sde, identity).await?;
    let item = load_items(db, sde, ItemQuery::Id(hull.ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if i64::from(item.type_id) != ship_type { return Err(refuse()); }
    let fighter_type = i32::try_from(fighter_type).map_err(|_| refuse())?;
    let spec = pin.fighters().and_then(|definitions| definitions.carrier.iter().find(|spec| spec.type_id == fighter_type)).ok_or_else(refuse)?;
    let Some(slot) = spec.slots.iter().find(|slot| slot.slot == 2 && slot.charges.is_some()) else { return Ok(Value::None) };
    let fit = crate::services::fit::Fit::load(db, sde.clone(), hull.owner, hull.ship).await?;
    let value = crate::services::fit::fighters::rearm_seconds(sde, &fit.dogma, fighter_type, slot).ok_or_else(refuse)?;
    Ok(Value::Float(value))
}

pub(crate) async fn snapshot(identity: &Identity, db: &Db, sde: &Arc<Sde>, world: &World) -> Result<Value, CallError> {
    let hull = admission::selected_hull(db, sde, identity).await?;
    let tubes = fighters::tubes::list(db, hull.ship).await.map_err(db_err)?;
    let mut in_tubes = Vec::new();
    let mut in_space = Vec::new();
    let mut states = Vec::new();
    for tube in tubes {
        let Some(squadron) = tube.squadron_id else { continue };
        let Some(header) = fighters::read(db, squadron).await.map_err(db_err)? else { continue };
        if header.controller_ship_id != Some(hull.ship) || header.controller_character_id != Some(hull.owner) { continue; }
        let Some(item) = load_items(db, sde.as_ref(), ItemQuery::Id(squadron)).await.map_err(db_err)?.into_iter().next() else { continue };
        if item.owner_id != hull.owner || !item.singleton || item.quantity <= 0 { continue; }
        let tube_flag = i64::from(tube.tube_flag);
        if item.location_id == hull.system && item.flag_id == 0 {
            in_space.push(wire::row(tube_flag, squadron, item.type_id, item.quantity));
            if let Some(state) = space_state(world, db, &header, squadron, item.type_id, hull.system).await? { states.push(state); }
        } else {
            in_tubes.push(wire::row(tube_flag, squadron, item.type_id, item.quantity));
        }
    }
    Ok(Value::Tuple(vec![Value::List(in_tubes), Value::List(in_space), Value::Dict(states)]))
}

/// Durable task statuses the client needs replayed after the snapshot response.
pub(crate) async fn busy(identity: &Identity, db: &Db, sde: &Arc<Sde>) -> Result<Vec<Busy>, CallError> {
    let hull = admission::selected_hull(db, sde, identity).await?;
    let mut busy = Vec::new();
    for tube in fighters::tubes::list(db, hull.ship).await.map_err(db_err)? {
        if tube.task.is_none() || !matches!(tube.phase.as_str(), LOADING | UNLOADING | LAUNCHING | RECALLING | LANDING | REFUELLING) { continue; }
        busy.push(Busy { tube: i64::from(tube.tube_flag), phase: tube.phase, started: tube.started_at, deadline: tube.deadline });
    }
    Ok(busy)
}

async fn space_state(world: &World, db: &Db, header: &fighters::Squadron, squadron: i64, type_id: i32, system: i64) -> Result<Option<(Value, Value)>, CallError> {
    let definitions = crate::lua::retained_content(&header.content_namespace, &header.content_version)?
        .fighters().ok_or_else(|| db_err(anyhow::anyhow!("missing retained fighter content")))?.clone();
    let Some(spec) = definitions.carrier.iter().find(|spec| spec.type_id == type_id) else { return Ok(None) };
    let now = infinity_core::time::filetime_now();
    let actor_spec = spec.clone();
    let generation = header.roster_generation;
    let actor = world.with(system, move |s| -> Option<Result<(Value, Value), &'static str>> {
        let (record, _, membership) = s.installed_squadron(squadron)?;
        if s.persistent_generation(squadron) != Some(membership)
            || record.identity().is_none_or(|identity| identity.roster_generation != generation) { return None; }
        let members: Vec<MemberSlots> = record.checkpointable().map(|member| member.slots).collect();
        Some(wire::ability_state(squadron, &actor_spec, &members, now))
    }).await;
    match actor {
        Some(Some(state)) => return state.map(Some).map_err(|error| CallError::Internal(anyhow::anyhow!("{error}"))),
        Some(None) | None => {}
    }
    let roster = members::list(db, squadron, generation).await.map_err(db_err)?;
    let rows = abilities::member_states_read(db, squadron, generation).await.map_err(db_err)?;
    let mut slots = vec![[None; 3]; roster.len()];
    for row in &rows {
        let Some(index) = roster.iter().position(|member| member.member_incarnation == row.member_incarnation) else {
            return Err(CallError::Internal(anyhow::anyhow!("fighter member ability row has no live member")));
        };
        let Ok(slot) = usize::try_from(row.slot) else { return Err(CallError::Internal(anyhow::anyhow!("invalid fighter ability slot"))) };
        let Some(target) = slots.get_mut(index).and_then(|slots| slots.get_mut(slot)) else {
            return Err(CallError::Internal(anyhow::anyhow!("invalid fighter ability slot")));
        };
        if target.is_some() { return Err(CallError::Internal(anyhow::anyhow!("duplicate fighter ability slot row"))); }
        let cooldown = match (row.cooldown_start, row.cooldown_end) {
            (Some(started_at), Some(ends_at)) => Some(Cooldown { started_at, ends_at }),
            (None, None) => None,
            _ => return Err(CallError::Internal(anyhow::anyhow!("partial fighter cooldown"))),
        };
        *target = Some(MemberSlot { remaining: row.remaining, cooldown });
    }
    let state = wire::ability_state(squadron, spec, &slots, now).map_err(|error| CallError::Internal(anyhow::anyhow!("{error}")))?;
    Ok(Some(state))
}
