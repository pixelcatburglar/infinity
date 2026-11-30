//! Typed `fighterMgr` bridge bound to the admitted invocation's registry
//! snapshot. The snapshot is read-only; Load uses the same pinned package for
//! its definitions, namespace, version and durable task.

use std::sync::Arc;

use marshal::Value;

use crate::client::Client;
use crate::lua::content::PinnedPolicy;
use infinity_service::call::{CallError, notify_error};
use infinity_service::identity::Identity;

pub(crate) struct FighterInvocation {
    pub identity: Identity,
    pub user: i64,
    pub host: Arc<crate::lua::reload::Host>,
    pub pin: Option<PinnedPolicy>,
}

fn refuse() -> CallError { notify_error(infinity_core::messages::fighters::UNAVAILABLE) }

fn pair(args: &Value) -> Result<(i64, i64), CallError> {
    match args {
        Value::Tuple(items) => match items.as_slice() {
            [Value::Int(fighter), Value::Int(tube)] if *fighter > 0 && *tube > 0 => Ok((*fighter, *tube)),
            _ => Err(refuse()),
        },
        _ => Err(refuse()),
    }
}

fn single(args: &Value) -> Result<i64, CallError> {
    match args {
        Value::Tuple(items) => match items.as_slice() {
            [Value::Int(id)] if *id > 0 => Ok(*id),
            _ => Err(refuse()),
        },
        _ => Err(refuse()),
    }
}

fn no_kwargs(kwargs: &Value) -> bool {
    matches!(kwargs, Value::None) || matches!(kwargs, Value::Dict(entries) if entries.is_empty())
}

fn ids(args: &Value) -> Result<Vec<i64>, CallError> {
    match args {
        Value::Tuple(items) => match items.as_slice() {
            [Value::List(values)] if !values.is_empty() && values.len() <= crate::space::fighters::tubes::MAX_TUBES => values.iter().map(|value| match value {
                Value::Int(id) if *id > 0 => Ok(*id),
                _ => Err(refuse()),
            }).collect(),
            _ => Err(refuse()),
        },
        _ => Err(refuse()),
    }
}

fn movement(args: &Value) -> Result<(Vec<i64>, crate::space::fighters::movement::ManualMovement), CallError> {
    use crate::space::fighters::movement::ManualMovement;
    let Value::Tuple(args) = args else { return Err(refuse()) };
    let [Value::List(items), command @ (Value::Bytes(_) | Value::SharedBytes(_)), rest @ ..] = args.as_slice() else { return Err(refuse()) };
    if items.is_empty() || items.len() > crate::space::fighters::tubes::MAX_TUBES { return Err(refuse()); }
    let ids = items.iter().map(|value| match value { Value::Int(id) if *id > 0 => Ok(*id), _ => Err(refuse()) }).collect::<Result<Vec<_>, _>>()?;
    let number = |value: &Value| match value { Value::Int(n) => Some(*n as f64), Value::Float(n) if n.is_finite() => Some(*n), _ => None };
    let movement = match (command.as_bytes().expect("byte string command"), rest) {
        (b"STOP", []) => ManualMovement::Stop,
        (b"GOTO_POINT", [Value::Tuple(point) | Value::List(point)]) if point.len() == 3 => {
            ManualMovement::Point([number(&point[0]).ok_or_else(refuse)?, number(&point[1]).ok_or_else(refuse)?, number(&point[2]).ok_or_else(refuse)?])
        }
        (command @ (b"FOLLOW" | b"ORBIT"), [Value::Int(target), range]) if *target > 0 => {
            let range = number(range).filter(|value| *value >= 0.0 && (*value as f32).is_finite()).ok_or_else(refuse)? as f32;
            ManualMovement::Follow { target: *target, range, orbit: command == b"ORBIT" }
        }
        _ => return Err(refuse()),
    };
    Ok((ids, movement))
}

/// Decode the whole public shape before admitting any actor mutation.
fn ability(args: &Value, activate: bool) -> Result<(Vec<i64>, u8, Option<crate::space::fighters::abilities::Target>), CallError> {
    use crate::space::fighters::abilities::Target;
    let Value::Tuple(args) = args else { return Err(refuse()) };
    let [Value::List(items), Value::Int(slot), rest @ ..] = args.as_slice() else { return Err(refuse()) };
    let slot = u8::try_from(*slot).ok().filter(|slot| *slot < 3).ok_or_else(refuse)?;
    if items.is_empty() || items.len() > crate::space::fighters::tubes::MAX_TUBES { return Err(refuse()); }
    let ids = items.iter().map(|item| match item {
        Value::Int(id) if *id > 0 => Ok(*id),
        _ => Err(refuse()),
    }).collect::<Result<Vec<_>, _>>()?;
    if !activate {
        return if rest.is_empty() { Ok((ids, slot, None)) } else { Err(refuse()) };
    }
    let target = match rest {
        [] => Target::SelfOnly,
        [Value::Int(id)] if *id > 0 => Target::Item(*id),
        [Value::Tuple(point) | Value::List(point)] if point.len() == 3 => {
            let mut coordinates = [0.0; 3];
            for (coordinate, value) in coordinates.iter_mut().zip(point) {
                *coordinate = match value {
                    Value::Float(value) if value.is_finite() => *value,
                    Value::Int(value) => *value as f64,
                    _ => return Err(refuse()),
                };
            }
            Target::Point(coordinates)
        }
        _ => return Err(refuse()),
    };
    Ok((ids, slot, Some(target)))
}

fn failure() -> Value {
    infinity_service::values::user_error(infinity_core::messages::MSG_CUSTOM_NOTIFY, vec![("notify".into(), Value::unicode(infinity_core::messages::fighters::UNAVAILABLE))])
}

/// Serve `GetFightersForShip` for the authenticated client itself.
pub(crate) async fn snapshot(c: &Client, invocation: FighterInvocation) -> Result<Value, CallError> {
    if c.login.user_id != invocation.user || c.session.int("charid") != Some(invocation.identity.char_id) { return Err(refuse()); }
    let value = crate::services::fighters::snapshot(&invocation.identity, &c.db, &c.sde, &c.world).await?;
    for busy in crate::services::fighters::busy(&invocation.identity, &c.db, &c.sde).await? {
        let started = busy.started.map(Value::Int).unwrap_or(Value::None);
        let deadline = busy.deadline.map(Value::Int).unwrap_or(Value::None);
        let _ = c.notify_tx.send(("OnFighterTubeTaskStatus".to_owned(), vec![
            Value::Int(busy.tube), Value::str(busy.phase.as_str()), started, deadline, Value::None,
        ]));
    }
    if let (Some(system), Some(controller)) = (invocation.identity.system_id, invocation.identity.ship_id) {
        let owner = invocation.identity.char_id;
        if let Some(replay) = c.world.with(system, move |actor| actor.fighter_active_replay(owner, controller)).await {
            for args in replay.map_err(|error| CallError::Internal(anyhow::anyhow!("{error}")))? {
                let _ = c.notify_tx.send(("OnFighterAbilitySlotActivated".to_owned(), args));
            }
        }
    }
    Ok(value)
}

/// Execute one typed mutation bound to the same pinned package as the call.
pub(crate) async fn run(c: &Client, invocation: FighterInvocation, method: &str, args: Value, kwargs: Value) -> Result<Value, CallError> {
    if c.login.user_id != invocation.user || c.session.int("charid") != Some(invocation.identity.char_id) { return Err(refuse()); }
    match method {
        "CmdActivateAbilitySlots" | "CmdDeactivateAbilitySlots" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let activate = method == "CmdActivateAbilitySlots";
            let (ids, slot, target) = ability(&args, activate)?;
            if activate {
                let pin = invocation.pin.ok_or_else(refuse)?;
                invocation.host.admit(&pin).map_err(|_| refuse())?;
            }
            crate::services::fighters::abilities::command(invocation.identity, c.db.clone(), c.world.clone(), ids, slot, target).await
        }
        "GetFighterAbilityRearmPerChargeBonusTime" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let (ship_type, fighter_type) = pair(&args)?;
            let pin = invocation.pin.ok_or_else(refuse)?;
            crate::services::fighters::rearm_quote(&invocation.identity, &c.db, &c.sde, ship_type, fighter_type, &pin).await
        }
        "ExecuteMovementCommandOnFighters" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let (ids, command) = movement(&args)?;
            let system = invocation.identity.system_id.ok_or_else(refuse)?;
            let identity = invocation.identity;
            if !c.world.with(system, move |actor| actor.move_fighters(identity, ids, command)).await.unwrap_or(false) { return Err(refuse()); }
            Ok(Value::None)
        }
        "LoadFightersToTube" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let pin = invocation.pin.ok_or_else(refuse)?;
            let (fighter, tube) = pair(&args)?;
            invocation.host.admit(&pin).map_err(|_| refuse())?;
            crate::services::fighters::load(&invocation.identity, &c.db, &c.world, &c.sde, fighter, tube, pin).await?;
            Ok(Value::None)
        }
        "UnloadTubeToFighterBay" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let tube = single(&args)?;
            crate::services::fighters::unload(&invocation.identity, &c.db, &c.world, &c.sde, tube).await?;
            Ok(Value::None)
        }
        "LaunchFightersFromTubes" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let tubes = ids(&args)?;
            let pin = invocation.pin.ok_or_else(refuse)?;
            invocation.host.admit(&pin).map_err(|_| refuse())?;
            let results = crate::services::fighters::launch(&invocation.identity, &c.db, &c.world, &c.sde, &tubes).await?;
            let mut by_tube = std::collections::HashMap::new();
            for result in results { by_tube.insert(result.tube, result.bound); }
            let mut out = Vec::with_capacity(tubes.len());
            for tube in tubes {
                out.push((Value::Int(tube), match by_tube.get(&tube) { Some(Some(_)) => Value::None, _ => failure() }));
            }
            Ok(Value::Dict(out))
        }
        "RecallFightersToTubes" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let fighters = ids(&args)?;
            let carrier = crate::services::fighters::admission::selected_hull(&c.db, &c.sde, &invocation.identity).await?;
            let rows = infinity_storage::dao::fighters::tubes::list(&c.db, carrier.ship).await.map_err(infinity_service::call::db_err)?;
            let mut plan = Vec::with_capacity(fighters.len());
            let mut unique: Vec<(i64, i64)> = Vec::new();
            for fighter in &fighters {
                let mut mapped = None;
                if let Some(header) = infinity_storage::dao::fighters::read(&c.db, *fighter).await.map_err(infinity_service::call::db_err)? {
                    if header.controller_ship_id == Some(carrier.ship) && header.controller_character_id == Some(carrier.owner) {
                        if let Some(row) = rows.iter().find(|row| row.squadron_id == Some(*fighter)) {
                            let flag = i64::from(row.tube_flag);
                            mapped = Some(flag);
                            if !unique.contains(&(flag, *fighter)) { unique.push((flag, *fighter)); }
                        }
                    }
                }
                plan.push((*fighter, mapped));
            }
            let mut outcomes = std::collections::HashMap::new();
            if !unique.is_empty() {
                let results = crate::services::fighters::recall(&invocation.identity, &c.db, &c.world, &c.sde, &unique).await?;
                for ((flag, fighter), result) in unique.iter().copied().zip(results) {
                    outcomes.insert((flag, fighter), result.outcome);
                }
            }
            let mut out = Vec::with_capacity(plan.len());
            for (fighter, tube) in plan {
                let value = match tube.and_then(|tube| outcomes.get(&(tube, fighter))) {
                    Some(crate::services::fighters::RecallOutcome::Refused) | None => failure(),
                    Some(_) => Value::None,
                };
                out.push((Value::Int(fighter), value));
            }
            Ok(Value::Dict(out))
        }
        "CmdAbandonFighter" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let fighter = single(&args)?;
            crate::services::fighters::custody::abandon(&invocation.identity, &c.db, &c.world, &c.sde, fighter).await?;
            Ok(Value::None)
        }
        "CmdScoopAbandonedFighterFromSpace" => {
            if !no_kwargs(&kwargs) { return Err(refuse()); }
            let (fighter, flag) = pair(&args)?;
            crate::services::fighters::custody::scoop(&invocation.identity, &c.db, &c.world, &c.sde, fighter, flag).await?;
            Ok(Value::None)
        }
        _ => Err(refuse()),
    }
}
