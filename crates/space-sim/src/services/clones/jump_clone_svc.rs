//! jumpCloneSvc RPC adapter, mirroring clonejumpsvc.py.
//! Reads game.jump_clones and item custody through the clone DAOs; body mutation
//! lives in the lifecycle, invitation and transition modules.

use super::{invitations, lifecycle, policy, transition, CloneEffect, MAX_CLONE_NAME_LENGTH};
use infinity_service::values::crowset; use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult};
use std::sync::Arc;
use infinity_core::{
    consts::{GM_ROLES, ROLE_QA, TYPE_CAPSULE},
    messages,
};
use infinity_core::session::OnlineSession;
use {crate::{client::Client, db::outbox::Outbox, services::{effects::online, trade}}, infinity_storage::dao::{characters::clones as clone_dao, items::clones as item_dao}};  use infinity_service::identity::Identity;
use infinity_core::time::filetime_now;
use marshal::{DbRowDescriptor, DbType, Value};


fn jump_arguments(args: &[Value]) -> Option<(i64, i64, f64, bool)> {
    let [destination, clone, quote, Value::Bool(confirmed)] = args else { return None };
    let quote = match quote { Value::Int(v) => *v as f64, Value::Float(v) => *v, _ => return None };
    if !quote.is_finite() || quote < 0.0 { return None; }
    Some((infinity_service::call::value_positive_id(Some(destination))?, infinity_service::call::value_positive_id(Some(clone))?, quote, *confirmed))
}

fn clone_name_arguments(args: &[Value]) -> Option<(i64, &str)> {
    let [id, Value::Unicode(name)] = args else { return None };
    if name.chars().count() > MAX_CLONE_NAME_LENGTH || name.contains('\0') { return None; }
    Some((infinity_service::call::value_positive_id(Some(id))?, name))
}

fn invalid() -> CallError { notify_error(messages::clones::INVALID_ARGUMENTS) }

/// One clone row for station and ship lists. `ownerID` is the client's signed
/// I4; a value that does not fit is refused rather than truncated.
fn clone_rows(rows: &[clone_dao::CloneRow]) -> Result<Value, CallError> {
    if rows.iter().any(|row| i64::from(i32::try_from(row.owner_id).ok().filter(|id| *id > 0).unwrap_or(0)) != row.owner_id) {
        return Err(notify_error(messages::clones::INVALID_ARGUMENTS));
    }
    let header = DbRowDescriptor::new([
        ("jumpCloneID", DbType::I8), ("ownerID", DbType::I4),
        ("locationID", DbType::I8), ("typeID", DbType::I4), ("cloneName", DbType::WStr),
    ]);
    let lines = rows.iter().map(|r| header.row(&[
        Value::Int(r.clone_id), Value::Int(r.owner_id), Value::Int(r.location_id),
        Value::Int(TYPE_CAPSULE as i64), Value::unicode(&r.name),
    ])).collect();
    Ok(crowset(&header, lines))
}

async fn clone_state(c: &Client, me: i64, station_only: bool) -> CallResult {
    c.db.transaction(
        |tx, _: &mut Outbox| Box::pin(async move {
            tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").await.map_err(db_err)?;
            let character = clone_dao::character_state(tx, me).await.map_err(db_err)?
                .ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
            let mut rows = clone_dao::clones(tx, me).await.map_err(db_err)?;
            if station_only {
                rows.retain(|r| Some(r.location_id) == character.station_id);
                return Ok(clone_rows(&rows)?);
            }
            let header = DbRowDescriptor::new([("jumpCloneID", DbType::I8), ("typeID", DbType::I4)]);
            let mut implants = Vec::new();
            for row in &rows {
                for item in item_dao::list(tx, me, row.clone_id).await.map_err(db_err)? {
                    implants.push(header.row(&[Value::Int(row.clone_id), Value::Int(i64::from(item.type_id))]));
                }
            }
            Ok(infinity_service::values::keyval([
                ("clones", clone_rows(&rows)?),
                ("implants", crowset(&header, implants)),
                ("timeLastJump", character.last_clone_jump.map(Value::Int).unwrap_or(Value::None)),
            ]))
        }),
        |value, _: Outbox| async move { Ok(value) },
    ).await
}

fn dispatch_effects(c: &mut Client, outbox: Outbox<CloneEffect>) -> Result<(), CallError> {
    let world = c.world.clone();
    online::dispatch_mixed_entries((), outbox, &world,
        |effect| match effect { CloneEffect::Online(change) => Ok(change), other => Err(other) },
        |effect| match effect { CloneEffect::Trade(effects) => trade::dispatch((), effects, &world), CloneEffect::Online(_) => unreachable!() },
        |notification| online::dispatch_notification(notification, &world, &c.notify_tx, c.session.int("charid")))
}

#[derive(Clone)]
enum Mutation {
    Install,
    Destroy(i64),
    Rename(i64, String),
    Reset,
    ShipJump(i64, f64, bool, crate::space::clone_bays::LandingAdmission, crate::space::system::boarding::transitions::arrival::Admission),
    Jump(i64, i64, f64, bool),
}

async fn mutate(c: &mut Client, mutation: Mutation) -> CallResult {
    let id = Identity::from_session(&c.session);
    if id.char_id <= 0 { return Err(invalid()); }
    let now = filetime_now();
    let _guard = infinity_economy::market::lock().await;
    let char_id = id.char_id;
    // A ship jump revalidates its captured actor, session and sampled landing
    // against the live destination before the first SQL lock. The checkpoint
    // gate is held through commit and publication, so the carrier cannot move,
    // refit or lose its facility in between.
    let gate = match &mutation {
        Mutation::ShipJump(_, _, _, landing, admitted) => {
            let system = admitted.system();
            let landing = *landing;
            if c.world.online_session(char_id).as_ref() != Some(admitted.session()) { return Err(invalid()); }
            // The gate is taken first, then the captured actor, session and
            // landing are checked against it; a replacement actor or a moved,
            // refitted or retired bay refuses before any SQL lock.
            let gate = c.world.lock_condition_snapshot(system).await.map_err(db_err)?;
            admitted.check(&c.world)?;
            let sampled = c.world.with(system, move |actor| actor.admit_clone_landing(landing.ship, landing.landing_meters)).await.flatten();
            if sampled != Some(landing) { return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND)); }
            Some(gate)
        }
        _ => None,
    };
    let fences = online::capture_online_fences(&c.world, &[char_id]).await;
    let db = c.db.clone();
    let sde = c.sde.clone();
    let result = db.transaction(
        |tx, outbox: &mut Outbox<CloneEffect>| {
            let sde = sde.clone();
            let id = Identity { char_id: id.char_id, ship_id: id.ship_id, corp_id: id.corp_id, station_id: id.station_id, system_id: id.system_id };
            let mutation = mutation.clone();
            let fences = fences.clone();
            Box::pin(async move {
                match mutation {
                    Mutation::Install => { lifecycle::install_tx(tx, outbox, &sde, &id, now).await?; Ok((None, None)) }
                    Mutation::Destroy(clone) => { lifecycle::destroy_tx(tx, outbox, &sde, &id, clone).await?; Ok((None, None)) }
                    Mutation::Rename(clone, name) => { lifecycle::rename_tx(tx, outbox, &id, clone, &name).await?; Ok((None, None)) }
                    Mutation::Reset => { lifecycle::reset_tx(tx, outbox, &id).await?; Ok((None, None)) }
                    Mutation::ShipJump(clone, quote, confirmed, landing, admitted) => transition::jump_to_ship_tx(tx, outbox, &sde, &fences, &id, clone, quote, confirmed, now, landing).await.map(|jump| (Some(jump), Some(admitted))),
                    Mutation::Jump(dest, clone, quote, confirmed) => transition::jump_tx(tx, outbox, &sde, &fences, &id, dest, clone, quote, confirmed, now).await.map(|jump| (Some(jump), None)),
                }
            })
        },
        |transition, outbox| async move {
            if let (Some(t), admitted) = transition {
                c.change_session(vec![
                    ("stationid", t.station.map(Value::Int).unwrap_or(Value::None)), ("solarsystemid", if t.station.is_some() { Value::None } else { Value::Int(t.system) }), ("solarsystemid2", Value::Int(t.system)),
                    ("constellationid", Value::Int(t.constellation)), ("regionid", Value::Int(t.region)),
                    ("shipid", Value::Int(t.capsule)),
                ]);
                c.world.notify_pilot(char_id, "OnJumpCloneTransitionCompleted", vec![]);
                if let (None, Some(prepared), Some(admitted)) = (t.station, t.prepared, admitted) {
                    let arrival = crate::space::system::boarding::transitions::arrival::current(&c.db, char_id).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
                    if arrival.capsule_id != t.capsule || arrival.solar_system_id != t.system { return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND)); }
                    // A refused publication keeps the durable receipt and lets the
                    // next session entry publish the same committed capsule from
                    // its row; a replacement session is never patched.
                    if let Err(error) = crate::space::system::boarding::transitions::arrival::publish(&c.world, &arrival, prepared, char_id, admitted).await {
                        tracing::warn!(target: "infinity_server::services::clones::jump_clone_svc", ?error, character = char_id, capsule = t.capsule, "clone arrival publication deferred to the next session entry");
                    }
                }
            }
            let result = dispatch_effects(c, outbox);
            crate::scheduler::wake();
            result?;
            Ok(Value::None)
        },
    ).await;
    drop(gate);
    result
}

async fn validate(c: &Client) -> CallResult {
    let id = Identity::from_session(&c.session);
    if id.char_id <= 0 { return Err(invalid()); }
    let now = filetime_now();
    let sde = c.sde.clone();
    c.db.transaction(
        |tx, _: &mut Outbox| {
            let sde = sde.clone();
            let id = Identity { char_id: id.char_id, ship_id: id.ship_id, corp_id: id.corp_id, station_id: id.station_id, system_id: id.system_id };
            Box::pin(async move { policy::validate_install_tx(tx, &sde, &id, now).await.map(Value::list) })
        },
        |value, _: Outbox| async move { Ok(value) },
    ).await
}
async fn ship_clone_state(c: &Client, args: &[Value]) -> CallResult {
    if !args.is_empty() { return Err(invalid()); }
    let me = c.session.int("charid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let ship = c.session.int("shipid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let sde = c.sde.clone();
    c.db.transaction(|tx, _: &mut Outbox| {
        let sde = sde.clone();
        Box::pin(async move { invitations::selected_ship_clones(tx, &sde, me, ship).await.and_then(|rows| clone_rows(&rows)) })
    }, |value, _: Outbox| async move { Ok(value) }).await
}
async fn installation_price(c: &Client) -> CallResult {
    let me = c.session.int("charid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let fee = invitations::pinned_price(&c.world, me).await
        .map(|amount| amount.wire_isk())
        .unwrap_or(infinity_config::game().clones.service_fee_isk);
    Ok(Value::Float(fee))
}


pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "jumpCloneSvc" { return None; }
    if super::super::current_location_binding(c, call).is_none() { return Some(Err(invalid())); }
    let me = c.session.int("charid").unwrap_or(0);
    let no_args = || if call.args.is_empty() { Ok(()) } else { Err(invalid()) };
    Some(match call.method {
        "GetCloneState" => match no_args() {
            Ok(()) if me > 0 => {
                // One legal resume point: an accepted installation is classified
                // here before the current persisted state is read.
                invitations::ownership::resume_guest(&c.world, me).await;
                clone_state(c, me, false).await
            }
            _ => Err(invalid()),
        },
        "GetStationCloneState" => match no_args() { Ok(()) if me > 0 => clone_state(c, me, true).await, _ => Err(invalid()) },
        "GetShipCloneState" => ship_clone_state(c, call.args).await,
        "GetNumClonesInPilotsStructure" => Ok(Value::Int(0)),
        "ValidateInstallJumpClone" => match no_args() { Ok(()) => validate(c).await, Err(e) => Err(e) },
        "GetPriceForClone" => match no_args() { Ok(()) => installation_price(c).await, Err(e) => Err(e) },
        "InstallCloneInStation" => match no_args() { Ok(()) => mutate(c, Mutation::Install).await, Err(e) => Err(e) },
        "InstallCloneInStructure" => Err(notify_error(messages::CLONE_STRUCTURE_INSTALL_UNSUPPORTED)),
        "OfferShipCloneInstallation" => match call.args { [value] => match infinity_service::call::value_positive_id(Some(value)) { Some(target) if me > 0 => invitations::offer(&c.world, me, target).await.map(|_| Value::None), _ => Err(invalid()) }, _ => Err(invalid()) },
        "AcceptShipCloneInstallation" => match no_args() {
            Ok(()) if me > 0 => {
                let Some(expected) = OnlineSession::from_session(&c.session) else { return Some(Err(invalid())); };
                let request = invitations::ownership::AcceptRequest { expected, sender: c.notify_tx.clone() };
                match invitations::ownership::accept(Arc::clone(&c.world), c.db.clone(), Arc::clone(&c.sde), request, filetime_now()).await {
                    Ok(()) => Ok(Value::None),
                    Err(error) => Err(error),
                }
            }
            _ => Err(invalid()),
        },
        "CancelShipCloneInstallation" => match no_args() { Ok(()) => { invitations::cancel(&c.world, me).await; Ok(Value::None) }, Err(e) => Err(e) },
        "DestroyInstalledClone" => match call.args { [value] => match infinity_service::call::value_positive_id(Some(value)) { Some(id) => mutate(c, Mutation::Destroy(id)).await, None => Err(invalid()) }, _ => Err(invalid()) },
        "SetJumpCloneName" => match clone_name_arguments(call.args) { Some((id, name)) => mutate(c, Mutation::Rename(id, name.to_owned())).await, None => Err(invalid()) },
        "CloneJump" => match jump_arguments(call.args) { Some((dest, clone, quote, confirmed)) => jump(c, dest, clone, quote, confirmed).await, None => Err(invalid()) },
        "ResetLastCloneJumpTime" => match no_args() {
            Err(e) => Err(e),
            Ok(()) if c.login.role & (GM_ROLES | ROLE_QA) == 0 => Err(notify_error(messages::clones::RESET_ROLE_REQUIRED)),
            Ok(()) => mutate(c, Mutation::Reset).await,
        },
        _ => return None,
    })
}
async fn jump(c: &mut Client, dest: i64, clone: i64, quote: f64, confirmed: bool) -> CallResult {
    let me = c.session.int("charid").filter(|id| *id > 0).ok_or_else(invalid)?;
    let row = clone_dao::clones(&c.db, me).await.map_err(db_err)?.into_iter().find(|row| row.clone_id == clone).ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
    if row.kind == clone_dao::CloneLocation::Station { return mutate(c, Mutation::Jump(dest, clone, quote, confirmed)).await; }
    if dest != row.location_id { return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND)); }
    let ship = row.location_id;
    let carrier = infinity_service::items::load_items(&c.db, &c.sde, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(invalid)?;
    // A carrier whose location is not a solar system is docked: it has no live
    // vat facility and cannot receive a clone jump.
    let system = carrier.location_id;
    if c.sde.map.system(system).is_none() { return Err(notify_error(messages::JUMP_CLONE_NOT_FOUND)); }
    c.world.system(system).await.map_err(db_err)?;
    // The landing gap comes from the invitation's admitted package, or from
    // the current approved package admitted once. That pin stays through the
    // transaction and its publication.
    let admitted_content = match c.world.with(system, move |actor| actor.clone_installation_admission(me)).await.flatten() {
        Some(admission) => admission,
        None => {
            let pin = crate::lua::content_policy("ship_clone_bays").map_err(|_| invalid())?;
            std::sync::Arc::new(crate::lua::admit_content(&pin).map_err(|_| invalid())?)
        }
    };
    let meters = admitted_content.policy().clone_bays().map(|bays| bays.landing_meters()).ok_or_else(invalid)?;
    let landing = c.world.with(system, move |actor| actor.admit_clone_landing(ship, meters)).await.flatten().ok_or_else(|| notify_error(messages::JUMP_CLONE_NOT_FOUND))?;
    let session = c.world.online_session(me).ok_or_else(invalid)?;
    let admitted = crate::space::system::boarding::transitions::arrival::Admission::capture(&c.world, system, session, c.login.client_id)?;
    let result = mutate(c, Mutation::ShipJump(clone, quote, confirmed, landing, admitted)).await;
    drop(admitted_content);
    result
}

#[cfg(all(test, feature = "tests-ships"))] mod tests;
