//! The beyonce remote ballpark service uses the space actor and SDE gate data.
//! Belt rats spawn after actual warp exit; pending callbacks do not survive cancellation or restart.
//! Explicit stop and movement commands cancel an arrival jump cloak.
//! Warp target visibility comes from the space actor, independently of client observers.
//! Point and bookmark navigation and diagnostics use the current system actor;
//! bookmark access is resolved by the bookmark service. Fleet warp requests carry
//! the client's `fleetFormationSettings` dictionary, which is forwarded to fleet
//! authorization; single-pilot requests ignore it.
//! `michelle.py` receives a refusal for tutorial site positions; tutorial instances
//! are not modelled and that query uses no data or space state.
//! Fleet bridge commands retain their distinct beacon tuples and use the
//! live portal lifecycle plus the shared travel settlement.
//! Secure-container info reads the live actor's FILETIME deadline without
//! ownership, password access, persistence reads or lifetime renewal.
use super::*;
use crate::client::short;
use tracing::warn;

mod container_expiry;

fn wants_fleet(call: &Call<'_>) -> bool {
    call.kwargs.get("fleet").is_some_and(|v| matches!(v, Value::Bool(true)) || v.as_int().is_some_and(|i| i != 0))
}

async fn fleet_order(c: &Client, call: &Call<'_>) -> Result<Option<super::super::fleets::warp::Order>, CallError> {
    if wants_fleet(call) {
        super::super::fleets::warp::authorize(c, call.kwargs.get("fleetFormationSettings")).await.map(Some)
    } else {
        Ok(None)
    }
}
fn space_binding(c: &Client, call: &Call<'_>) -> Result<(), CallError> {
    let invalid = || infinity_service::call::notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID);
    let system = c.session.int("solarsystemid").ok_or_else(invalid)?;
    if !call.bound || c.session.int("stationid").is_some()
        || !matches!(call.bind_params, Some(Value::Int(id)) if *id == system)
        || !(matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(v) if v.is_empty())) {
        return Err(invalid());
    }
    Ok(())
}

fn lifecycle_args<const N: usize>(c: &Client, call: &Call<'_>) -> Result<[i64; N], CallError> {
    let invalid = || infinity_service::call::notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID);
    space_binding(c, call)?;
    if call.args.len() != N { return Err(invalid()); }
    let mut ids = [0; N];
    for (id, value) in ids.iter_mut().zip(call.args) {
        match value { Value::Int(value) if *value > 0 => *id = *value, _ => return Err(invalid()) }
    }
    Ok(ids)
}

async fn lifecycle_command(c: &Client, call: &Call<'_>) -> CallResult {
    let resources = crate::services::sovereignty::Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() };
    let identity = Identity::from_session(&c.session);
    match call.method {
        "CmdTransferCorpAssetOwnership" => {
            let [item, old_owner, new_owner] = lifecycle_args(c, call)?;
            if infinity_storage::dao::skyhooks::read(&c.db, item).await.map_err(infinity_service::call::db_err)?.is_some() {
                crate::services::skyhooks::ownership::transfer(
                    crate::services::skyhooks::rpc::resources(c), identity, item, old_owner, new_owner,
                ).await?;
            } else {
                crate::services::sovereignty::lifecycle::transfer(resources, identity, item, old_owner, new_owner).await?;
            }
        }
        _ => {
            let [item] = lifecycle_args(c, call)?;
            crate::services::sovereignty::lifecycle::destruct(resources, identity, item, call.method == "CmdSelfDestructStructure").await?;
        }
    }
    Ok(Value::None)
}
async fn skyhook_component(c: &mut Client, call: &Call<'_>) -> CallResult {
    space_binding(c, call)?;
    let invalid = || infinity_service::call::notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID);
    let [Value::Int(item), component, method, args @ ..] = call.args else { return Err(invalid()) };
    if *item <= 0 { return Err(invalid()); }
    let component=component.as_text().ok_or_else(invalid)?;
    let method=method.as_text().ok_or_else(invalid)?;
    if component.as_ref()=="mercenaryDen" {
        crate::services::mercenary_dens::components::call(c,*item,&component,&method,args).await
    } else {
        crate::services::skyhooks::components::call(c,*item,&component,&method,args).await
    }
}



pub(crate) async fn stop(identity: &Identity, world: &space::World, space_system: Option<i64>) -> CallResult {
    movement(identity, world, space_system, crate::space::system::navigation::NavigationCommand::Stop).await
}

pub(crate) async fn orbit(identity: &Identity, world: &space::World, space_system: Option<i64>, target: i64, range: f32) -> CallResult {
    movement(identity, world, space_system, crate::space::system::navigation::NavigationCommand::Orbit { target, range }).await
}

pub(crate) async fn follow_ball(identity: &Identity, world: &space::World, space_system: Option<i64>, target: i64, range: f32) -> CallResult {
    movement(identity, world, space_system, crate::space::system::navigation::NavigationCommand::Follow { target, range }).await
}

/// `login_user` is the owning server account ID: the belt-arrival callback forwards it
/// to `belt_rats` for its spawn info log and uses it in the callback failure warning.
pub(crate) async fn warp_to_ball(
    identity: &Identity, db: &crate::db::Db, world: &std::sync::Arc<space::World>, sde: &infinity_sde::Sde,
    space_system: Option<i64>, login_user: i64,
    target: i64, by_pilot: bool, min_range: f64, mut order: Option<super::super::fleets::warp::Order>,
) -> CallResult {
    let me = identity.char_id;
    if by_pilot && order.as_ref().is_some_and(|order| !super::super::fleets::warp::permits_target(order, target)) {
        return Ok(Value::None);
    }
    let found = if let Some(sys) = space_system {
        world.with(sys, move |s| {
            let b = if by_pilot { s.pilot_ball(target) } else { s.ball(target) }?;
            if !s.visible_to(me, b.id)
                || (by_pilot && (b.char_id != Some(target) || b.owner_id != target)) { return None; }
            Some((b.id, b.position_at(s.now_ms()), b.radius as f64, s.warp_in(b.id)))
        }).await.flatten()
    } else {
        None
    };
    let Some((id, pos, radius, warp_in)) = found else {
        return Ok(Value::None);
    };
    if by_pilot {
        if let Some(order) = order.as_mut() { super::super::fleets::warp::target(order, target, id); }
    }
    let on_exit: Option<ArrivalCallback> = if !by_pilot {
        space_system.map(|system| {
            let db = db.clone();
            let world = std::sync::Arc::downgrade(world);
            let user = login_user;
            Box::new(move |s: &mut space::System| {
                s.defer(async move {
                    let Some(world) = world.upgrade() else { return };
                    if let Err(e) = crate::services::exploration::belt_rats(&db, &world, user, system, id, pos).await {
                        warn!(target: "infinity_server::services::ship::beyonce", user, "belt rats at {}: {}", id, crate::services::exploration::err_text(e));
                    }
                });
            }) as ArrivalCallback
        })
    } else { None };
    // Suns, planets, moons and belts land at their warp-in point, not off the surface.
    let destination = if !by_pilot && sde.map.celestial(id).is_some() {
        Value::dict([("celestialID", Value::Int(id))])
    } else { Value::Dict(vec![]) };
    match warp_in {
        Some(point) => warp_destination(identity, db, world, space_system, order, WarpDestination::Ordinary { point, object_radius: None, min_range }, on_exit, destination).await,
        None => warp_destination(identity, db, world, space_system, order, WarpDestination::Ordinary { point: pos, object_radius: Some(radius), min_range }, on_exit, destination).await,
    }
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let a = call.args;
    Some(match (call.service, call.method) {
        ("beyonce", "GetContainerExpiryDate") => container_expiry::get(c, call).await,
        ("beyonce", "CmdTransferCorpAssetOwnership" | "CmdSelfDestructStructure" | "CmdAbortSelfDestructStructure") => lifecycle_command(c, call).await,
        ("beyonce", "CallComponentFromClient") if a.get(1).and_then(Value::as_text)
            .is_some_and(|component| component.as_ref() == "microJumpDriver") => deployables::micro_jump::call(c, call).await,
        ("beyonce", "CallComponentFromClient") if a.get(1).and_then(Value::as_text)
            .is_some_and(|component| matches!(component.as_ref(), "orbitalSkyhook" | "linkWithShip" | "mercenaryDen")) => skyhook_component(c, call).await,
        ("beyonce", "GetOperationSpawnpointPosition") => Err(infinity_service::call::notify_error(infinity_core::messages::npe::OPERATION_SITE_UNAVAILABLE)),
        ("beyonce", "BookmarkLocation") => super::super::bookmarks::beyonce::space_location(c, call).await,
        ("beyonce", "BookmarkScanResult") => super::super::bookmarks::beyonce::scan_result(c, call).await,
        // fleetSvc.py:GetFleetLocationAndInfo reads each member's pos as an (x, y, z) tuple.
        ("beyonce", "GetFleetLocationAndInfo") => super::super::fleets::space_state::locations(c).await,
        // michelle.py:GetFleetState caches the state; fleetSvc.py reads its targetTags.
        ("beyonce", "GetFleetState") => super::super::fleets::space_state::get(c).await,
        // menusvc.py:TagItem sends (itemID, tag); a None tag clears via OnFleetStateChange.
        ("beyonce", "CmdFleetTagTarget") => super::super::fleets::space_state::tag(c, call).await,
        // menuFunctions.py:AbandonLoot/AbandonAllLoot sends the expanded ID list.
        ("beyonce", "CmdAbandonLoot") => {
            // Exactly one list of integer root IDs: anything else is a
            // protocol error, never a silently filtered list.
            let Some(list) = a.first().and_then(|v| v.items()) else {
                return Some(Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION)));
            };
            let Some(ids) = list.iter().map(|v| v.as_int()).collect::<Option<Vec<i64>>>() else {
                return Some(Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION)));
            };
            if ids.is_empty() { return Some(Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))); }
            crate::services::crimewatch::loot::abandon(&Identity::from_session(&c.session), c.session.sid, &c.db, &c.world, &c.sde, ids)
                .await.map(|_| Value::None)
        }
        ("beyonce", "UpdateStateRequest") => send_state(c).await.map(|_| Value::None),
        ("beyonce", "CmdGotoPoint") => navigation::goto_point(c, [f(a.first()), f(a.get(1)), f(a.get(2))]).await,
        ("beyonce", "CmdGotoBookmark") => navigation::goto_bookmark(c, a.first().and_then(|v| v.as_int()).unwrap_or(0)).await,
        ("beyonce", "CmdFleetRegroup") => super::super::fleets::navigation::regroup(c).await,
        ("beyonce", "AdminGetBubbleID") => navigation::bubble_id(c).await,
        ("beyonce", "GetRelativity") => navigation::relativity(c, [f(a.first()), f(a.get(1)), f(a.get(2))]).await,
        ("beyonce", "CmdGotoDirection") => {
            let dir = [f(a.first()), f(a.get(1)), f(a.get(2))];
            if !dir.iter().all(|v| v.is_finite()) { return Some(Ok(Value::None)); }
            movement(&Identity::from_session(&c.session), &c.world, c.session.int("solarsystemid"),
                crate::space::system::navigation::NavigationCommand::Direction(dir)).await
        }
        ("beyonce", "CmdAlignTo") => {
            if let Some(id) = call.kwargs.get("bookmarkID").and_then(|v| v.as_int()) {
                return Some(navigation::align_bookmark(c, id).await);
            }
            let target = call.kwargs.get("dstID").and_then(|v| v.as_int()).or_else(|| a.first().and_then(|v| v.as_int()));
            match target {
                Some(target) => movement(&Identity::from_session(&c.session), &c.world, c.session.int("solarsystemid"),
                    crate::space::system::navigation::NavigationCommand::AlignTo { target }).await,
                None => Ok(Value::None),
            }
        }
        ("beyonce", "CmdStop") => stop(&Identity::from_session(&c.session), &c.world, c.session.int("solarsystemid")).await,
        ("beyonce", "CmdSetSpeedFraction") => {
            let frac = f(a.first()) as f32;
            if !frac.is_finite() { return Some(Ok(Value::None)); }
            movement(&Identity::from_session(&c.session), &c.world, c.session.int("solarsystemid"),
                crate::space::system::navigation::NavigationCommand::SpeedFraction(frac)).await
        }
        ("beyonce", "CmdFollowBall") | ("beyonce", "CmdOrbit") => {
            let target = a.first().and_then(|v| v.as_int()).unwrap_or(0);
            let range = f(a.get(1)) as f32;
            if !range.is_finite() { return Some(Ok(Value::None)); }
            let identity = Identity::from_session(&c.session);
            let system = c.session.int("solarsystemid");
            if call.method == "CmdOrbit" {
                orbit(&identity, &c.world, system, target, range).await
            } else {
                follow_ball(&identity, &c.world, system, target, range).await
            }
        }
        ("beyonce", "CmdWarpToStuff") if a.first().and_then(|v| v.as_text()).as_deref() == Some("externalDungeon") => {
            match a.get(1) {
                Some(identifier) => crate::services::exploration::dungeons::instances::warp(c, identifier).await,
                None => Err(notify_error(infinity_core::messages::exploration::GATE_UNAVAILABLE)),
            }
        }
        ("beyonce", "CmdWarpToStuff") if a.first().and_then(|v| v.as_text()).as_deref() == Some("scan") => {
            let target = a.get(1).and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default();
            let min_range = call.kwargs.get("minRange").and_then(|v| v.as_float()).unwrap_or(0.0);
            let order = match fleet_order(c, call).await { Ok(order) => order, Err(err) => return Some(Err(err)) };
            crate::services::exploration::warp_to_scan(c, &target, min_range, order).await
        }
        ("beyonce", "CmdWarpToStuff") if a.first().and_then(|v| v.as_text()).as_deref() == Some("bookmark") => {
            let id = a.get(1).and_then(|v| v.as_int()).unwrap_or(0);
            let min_range = call.kwargs.get("minRange").and_then(|v| v.as_float()).unwrap_or(0.0);
            let fleet = wants_fleet(call);
            navigation::warp_bookmark(c, id, min_range, fleet, call.kwargs.get("fleetFormationSettings")).await
        }
        ("beyonce", "CmdWarpToStuffAutopilot") if a.len() == 1 => {
            let target = a.first().and_then(|v| v.as_int()).unwrap_or(0);
            let order = match fleet_order(c, call).await { Ok(order) => order, Err(err) => return Some(Err(err)) };
            let min_range = call.kwargs.get("minRange").and_then(|v| v.as_float()).unwrap_or(0.0);
            warp_to_ball(&Identity::from_session(&c.session), &c.db, &c.world, &c.sde, c.session.int("solarsystemid"),
                c.login.user_id, target, false, min_range, order).await
        }
        ("beyonce", "CmdWarpToStuff") | ("beyonce", "CmdWarpToStuffAutopilot")
            if matches!(a.first().and_then(|v| v.as_text()).as_deref(), Some("item" | "char")) => {
            let order = match fleet_order(c, call).await { Ok(order) => order, Err(err) => return Some(Err(err)) };
            let target = a.get(1).and_then(|v| v.as_int()).unwrap_or(0);
            let min_range = call.kwargs.get("minRange").and_then(|v| v.as_float()).unwrap_or(0.0);
            // 'char': a fleet member's ship.
            let by_pilot = a.first().and_then(|v| v.as_text()).as_deref() == Some("char");
            warp_to_ball(&Identity::from_session(&c.session), &c.db, &c.world, &c.sde, c.session.int("solarsystemid"),
                c.login.user_id, target, by_pilot, min_range, order).await
        }
        // Other subject kinds require their own authoritative destination resolver.
        ("beyonce", "CmdWarpToStuff") | ("beyonce", "CmdWarpToStuffAutopilot") => Ok(Value::None),
        ("beyonce", "CmdJumpToFleetModuleBeacon") | ("beyonce", "CmdJumpToFleetDeployableBeacon") => {
            match lifecycle_args::<3>(c, call) {
                Ok(args) => jump_drive::jump(c, call.method == "CmdJumpToFleetDeployableBeacon", args).await,
                Err(error) => Err(error),
            }
        }
        ("beyonce", "CmdBridgeToFleetModuleBeacon") | ("beyonce", "CmdBridgeToFleetDeployableBeacon") => {
            match lifecycle_args::<3>(c, call) {
                Ok(args) => bridges::open(c, call.method == "CmdBridgeToFleetDeployableBeacon", args).await,
                Err(error) => Err(error),
            }
        }
        ("beyonce", "CmdJumpThroughFleet") => {
            match lifecycle_args::<4>(c, call) {
                Ok(args) => bridges::jump(c, args).await,
                Err(error) => Err(error),
            }
        }
        ("beyonce", "CmdGroupJumpToFleetModuleBeacon") | ("beyonce", "CmdGroupJumpToFleetDeployableBeacon") => {
            match lifecycle_args::<3>(c, call) {
                Ok(args) => conduit::jump(c, call.method == "CmdGroupJumpToFleetDeployableBeacon", args).await,
                Err(error) => Err(error),
            }
        }
        ("beyonce", "CmdStargateJump") => {
            let from_gate = a.first().and_then(|v| v.as_int()).unwrap_or(0);
            let to_gate = a.get(1).and_then(|v| v.as_int()).unwrap_or(0);
            stargate_jump(c, from_gate, to_gate).await
        }
        ("beyonce", "CmdDock") | ("beyonce", "CmdTurboDock") => {
            let station = a.first().and_then(|v| v.as_int()).unwrap_or(0);
            let identity = Identity::from_session(&c.session);
            let db = c.db.clone();
            let world = c.world.clone();
            let space_system = c.session.int("solarsystemid");
            match dock(&identity, &db, &world, space_system, station, Some(c)).await {
                Ok(change) => {
                    info!(target: "infinity_server::services::ship::beyonce", user = c.login.user_id, "ship {} docked at {station}", identity.ship_id.unwrap());
                    c.change_session(change.updates);
                    Ok(Value::None)
                }
                Err(error) => Err(error),
            }
        }
        ("beyonce", m) => {
            warn!(target: "infinity_server::services::ship::beyonce", user = c.login.user_id, "UNHANDLED {}::{m} args={} kwargs={}", call.service, short(&marshal::Value::Tuple(a.to_vec())), short(call.kwargs));
            Ok(Value::None)
        }
        _ => return None,
    })
}


