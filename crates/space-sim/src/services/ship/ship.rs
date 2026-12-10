//! Ship RPC routing for undocking, boarding, ejecting, stored ships, fitting, configuration,
//! deployment, drones and persistent `GetDirtTimestamp`/`ResetDirtTimestamp`.
//! `ballparkCommon/docking.py` defines NPC undock channels and initial velocity;
//! `eve/client/script/ui/shared/fitting/cleanShipButton.py` uses ship cleaning.
//! Data includes `game.ship_dirt`, game items and character locations, and the SDE
//! map and station graphics. Successful ordinary undocking records its lifecycle
//! event with the location change. GM departures share the same transaction and
//! publication core, using the final destination without an Undocked event.
//! Ordinary departures validate all four visible strategic-cruiser subsystems
//! against actual fitted rows, sharing CheckEnoughSubSystemToUndock admission.
//! Upwell undocking, structure `LeaveShip` and POS `SetShipPassword` are unsupported.
//! Crate fitting metadata uses the validated authored catalogue.
use super::*;

/// The caller must hold `economy` until session updates are handled.
pub(crate) struct Undocked {
    pub change: SessionChange,
    pub economy: infinity_economy::market::economy_lock::Guard,
    pub ship_guard: crate::space::ship_locks::ShipGuard,
}

pub(crate) async fn undock(identity: &Identity, db: &crate::db::Db, world: &space::World,
    sde: &std::sync::Arc<infinity_sde::Sde>, space_system: Option<i64>, alliance_id: Option<i64>) -> Result<Undocked, CallError> {
    depart(identity, db, world, sde, space_system, alliance_id, None, None).await.map(|(undocked, _)| undocked)
}

/// One station departure core, with either the ordinary exit channel or the
/// final GM space destination. The existing economy guard covers real trade
/// cancellation, the location commit, actor admission and session publication.
pub(super) async fn depart(identity: &Identity, db: &crate::db::Db, world: &space::World,
    sde: &std::sync::Arc<infinity_sde::Sde>, space_system: Option<i64>, alliance_id: Option<i64>,
    destination: Option<(i64, V3)>, expected: Option<&infinity_core::session::OnlineSession>)
    -> Result<(Undocked, Option<infinity_storage::dao::items::loading::Item>), CallError> {
    let (Some(station), Some(system), Some(ship)) = (identity.station_id, identity.system_id, identity.ship_id) else {
        return Err(CallError::User { msg: messages::MSG_CANT_UNDOCK_NOT_IN_STATION.into(), dict: vec![] });
    };
    let target_system = destination.map_or(system, |(system, _)| system);
    let admission = world.admission(target_system).map_err(db_err)?;
    let economy = infinity_economy::market::lock().await;
    let ship_guard = world.lock_ship(ship).await;
    admission.check().map_err(db_err)?;
    if let Some(expected) = expected {
        if world.online_session(identity.char_id).as_ref() != Some(expected) {
            return Err(infinity_service::call::notify_error(messages::gm::GM_TRANSPORT_CONFLICT));
        }
    }
    world.system_locked(target_system, &economy).await.map_err(CallError::Internal)?;
    let start = destination.map_or([0.0; 3], |(_, position)| position);
    let mut ball = balls::selected(identity, db, world, sde, space_system, alliance_id, ship, start).await?;
    if destination.is_none() {
        let st = required(sde.map.celestial(station), "station celestial")?;
        let spos = [required(st.x, "station x")?, required(st.y, "station y")?, required(st.z, "station z")?];
        let station_type = i32::try_from(required(st.type_id, "station type")?)
            .map_err(|_| CallError::Internal(anyhow::anyhow!("invalid SDE station type")))?;
        let group = sde.types.get(ball.ball.type_id).and_then(|ty| ty.group_id);
        undock_point::prepare(&mut ball.ball, sde.graphic_locations.get(station_type), group, spos,
            sde.celestial_radius(st), crate::space::collision::enabled(), crate::services::rand01);
    }
    let ancestry = ancestry(sde, target_system)?;
    crate::services::trade::on_leave_locked(db, world, sde, identity.char_id).await?;
    let character = identity.char_id;
    let position = ball.ball.pos;
    let market = &economy;
    let user = expected.and_then(|session| session.user_id);
    let identity = *identity;
    let transaction_sde = sde.clone();
    let (affiliation, hull) = db.transaction(
        |tx, outbox: &mut Outbox| {
            let sde = transaction_sde.clone();
            Box::pin(async move {
            let hull = if character != 0 {
                Some(transport::station::lock_hull(tx, &sde, &identity, user).await?)
            } else { None };
            if destination.is_none() {
                if let Some(hull) = &hull {
                    if !crate::services::fitting::subsystems::complete(tx, &sde, hull).await? {
                        return Err(crate::services::fitting::subsystems::refused());
                    }
                }
            }
            let affiliation = if character != 0 {
                let current = character_dao::current(tx, character).await.map_err(db_err)?
                    .ok_or_else(|| infinity_service::call::notify_error(messages::gm::GM_TRANSPORT_CONFLICT))?;
                let authority = infinity_storage::dao::characters::roles::authority(tx, character).await.map_err(db_err)?
                    .ok_or_else(|| CallError::User { msg: messages::MSG_CANT_UNDOCK_NOT_IN_STATION.into(), dict: vec![] })?;
                Some((current.corporation, current.alliance, authority))
            } else { None };
            item_dao::undock(tx, ship, target_system, position).await.map_err(db_err)?;
            if character != 0 && !character_dao::relocate(tx, character, ship, Some(station), system,
                None, target_system, ancestry.0, ancestry.1).await.map_err(db_err)? {
                return Err(infinity_service::call::notify_error(messages::gm::GM_TRANSPORT_CONFLICT));
            }
            if character != 0 && destination.is_none() {
                outbox.event(GameEvent::Undocked { char_id: character, ship_id: ship, station_id: station, system_id: system });
            }
            Ok((affiliation, hull.map(|hull| infinity_storage::dao::items::loading::Item {
                location_id: target_system, flag_id: 0, ..hull
            })))
            })
        },
        |(affiliation, hull), outbox| async move {
            if let Some((corp, alliance, _)) = &affiliation {
                ball.ball.corp_id = *corp;
                ball.ball.alliance_id = alliance.unwrap_or(-1);
            }
            publish_ship(world, target_system, ball, market).await?;
            crate::db::outbox::dispatch_world((affiliation, hull), outbox, world)
        },
    ).await?;
    let mut updates = vec![("stationid", Value::None), ("solarsystemid", Value::Int(target_system))];
    if destination.is_some() {
        updates.extend([("solarsystemid2", Value::Int(target_system)),
            ("constellationid", Value::Int(ancestry.0)), ("regionid", Value::Int(ancestry.1))]);
    }
    if let Some((corp, alliance, authority)) = affiliation {
        let changed = corp != identity.corp_id || alliance != alliance_id
            || world.online_session(character).is_some_and(|session|
                session.corporation_id != Some(corp) || session.alliance_id != alliance || session.corporation_role != authority.roles[0]);
        if changed {
            let opt = |value: Option<i64>| value.map(Value::Int).unwrap_or(Value::None);
            let hq = authority.headquarters.or_else(|| sde.npc_corporations.get(corp).and_then(|row| row.station_id));
            updates.extend([("corpid", Value::Int(corp)), ("allianceid", opt(alliance)), ("corprole", Value::Int(authority.roles[0])),
                ("rolesAtAll", Value::Int(authority.roles[0])), ("rolesAtHQ", Value::Int(authority.roles[1])),
                ("rolesAtBase", Value::Int(authority.roles[2])), ("rolesAtOther", Value::Int(authority.roles[3])), ("hqID", opt(hq))]);
            if corp != identity.corp_id { updates.push(("corpAccountKey", Value::Int(infinity_core::consts::ACCOUNT_CASH as i64))); }
        }
    }
    Ok((Undocked {
        change: SessionChange {
            updates,
        },
        economy,
        ship_guard,
    }, hull))
}

async fn undock_rpc(c: &mut Client) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let Undocked { change, economy, ship_guard } = undock(&identity, &c.db, &c.world, &c.sde,
        c.session.int("solarsystemid"), c.session.int("allianceid")).await?;
    info!(target: "infinity_server::services::ship::ship", user = c.login.user_id, "ship {} undocked from {} into {}", identity.ship_id.unwrap(), identity.station_id.unwrap(), identity.system_id.unwrap());
    c.change_session(change.updates);
    drop(ship_guard);
    drop(economy);
    Ok(Value::None)
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "SafeLogoff" | "AbortSafeLogoff" => Some(super::safe_logoff::dispatch(c, call).await),
        "SelfDestruct" | "AbortSelfDestruct" => Some(super::self_destruct::dispatch(c, call).await),
        "Undock" => Some(undock_rpc(c).await),
        "Board" => Some(super::boarding::board(c, call.args.first().and_then(|v| v.as_int()).unwrap_or(0), call.args.get(1).and_then(|v| v.as_int())).await),
        "StoreVessel" => Some(super::stored::store(c, call).await),
        "BoardStoredShip" => Some(super::stored::board(c, call).await),
        "LaunchFromContainer" => Some(super::stored::launch(c, call).await),
        "ScoopToSMA" => Some(super::stored::scoop::scoop(c, call).await),
        "Eject" => Some(super::eject::eject(c, call).await),
        "AssembleShip" => Some(crate::services::fitting::ship::assemble(c, call).await),
        "FitShips" => Some(crate::services::fitting::multi_fit::fit_ships(c, call).await),
        "CheckEnoughSubSystemToUndock" => Some(crate::services::fitting::subsystems::check(c, call).await),
        "GetDirtTimestamp" => Some(super::cleaning::get(c, call).await),
        "ResetDirtTimestamp" => Some(super::cleaning::reset(c, call).await),
        "LeaveShip" => Some(Err(infinity_service::call::notify_error(infinity_core::messages::ship::LEAVE_UNAVAILABLE))),
        "SetShipPassword" => Some(Err(infinity_service::call::notify_error(infinity_core::messages::ship::PASSWORD_UNAVAILABLE))),
        "GetShipFittingInfo" => Some(infinity_economy::crates::special::metadata(&c.sde, call, true)),
        "GetShipConfiguration" => Some(super::configuration::get(c, call).await),
        "ConfigureShip" => Some(super::configuration::configure(c, call).await),
        "Drop" => Some(super::deployment::drop_items(c, call).await),
        "Jettison" => Some(super::space_items::launch::jettison(c, call).await),
        "LaunchDrones" => Some(crate::services::drones::inventory::launch::launch(c, call).await),
        "ScoopDrone" => Some(crate::services::drones::inventory::returning::scoop(c, call).await),
        "Scoop" | "ScoopToFleetHangar" | "ScoopToInfrastructureHold" | "ScoopToMobileDepotHold" => {
            let destination_flag = match call.method {
                "ScoopToFleetHangar" => infinity_core::consts::FLAG_FLEET_HANGAR,
                "ScoopToInfrastructureHold" => infinity_core::consts::FLAG_COLONY_RESOURCES_HOLD,
                "ScoopToMobileDepotHold" => infinity_core::consts::FLAG_MOBILE_DEPOT_HOLD,
                _ => infinity_core::consts::FLAG_CARGO,
            };
            let Some(item) = (call.args.len() == 1 || call.method == "Scoop" && call.args.len() == 2 && call.args[1].as_text().is_some()).then_some(()).and_then(|()| call.args.first().and_then(|value| value.as_int())).filter(|id| *id > 0) else {
                return Some(Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION)));
            };
            let empty_kwargs = match &call.kwargs { marshal::Value::None => true, marshal::Value::Dict(rows) => rows.is_empty(), _ => false };
            if !empty_kwargs {
                return Some(Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION)));
            }
            if matches!(destination_flag, infinity_core::consts::FLAG_CARGO | infinity_core::consts::FLAG_FLEET_HANGAR) {
                match infinity_storage::dao::items::inventory::type_id(&c.db, item).await {
                    Ok(Some(kind)) => {
                        if c.sde.types.get(kind).and_then(|ty| ty.group_id) == Some(infinity_core::consts::GROUP_BIOMASS) {
                            return Some(super::corpse::scoop(&Identity::from_session(&c.session), &c.db, &c.world, &c.sde, item, destination_flag).await.map(|()| Value::None));
                        }
                        if super::space_items::physical_type(&c.sde, kind) {
                            if crate::services::inventory::secure::secure_type(&c.sde, kind) {
                                let password = call.args.get(1).and_then(Value::as_text).map(|password| password.into_owned());
                                if let Err(error) = crate::services::inventory::secure::scoop(c, item, password).await { return Some(Err(error)); }
                            } else if call.args.len() != 1 {
                                return Some(Err(infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION)));
                            }
                            return Some(super::space_items::scoop::scoop(c, call, item, destination_flag).await);
                        }
                    }
                    Err(error) => return Some(Err(db_err(error))),
                    _ => {}
                }
            }
            Some(super::deployables::operations::scoop(&Identity::from_session(&c.session), &c.db, &c.world, &c.sde, item, destination_flag).await.map(|()| Value::None))
        }
        _ => None,
    }
}
