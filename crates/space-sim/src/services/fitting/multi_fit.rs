//! Sequential station multi-fitting for `fittingSvc.py::DoFitManyShips` and
//! `shipfitting/fitting.py::GetKeyValForApplyingFit`.
//! Uses game items, persisted character locations, service-life damage and the
//! loaded SDE. Each hull and its exact material demand commit in one transaction;
//! earlier hulls survive a later shortage. The active ship is never changed.
//! Authorized corporate/container material is taken into the personal station
//! hangar before applying the shared fitting core. Material that cannot be fitted
//! because of skills or bay capacity remains there, owned by the character.
//! Structures, in-space fitting and implant injection are not supported.

mod stock;

use std::{collections::BTreeMap, sync::Arc};
use infinity_core::{consts::{CATEGORY_SHIP, FLAG_HANGAR, GROUP_CAPSULE}, messages};
use infinity_service::{call::{db_err, notify_error, Call, CallError, CallResult}, identity::Identity};
use infinity_storage::dao::characters::ship as character_ship;
use marshal::Value;
use crate::{client::Client, db::outbox::Outbox, services::{
    combat::loaded::Settlement,
    effects::online::{self, OnlinePolicy},
    inventory::{fitting::{application, parsing::{self, ParsedFit}, planning},
        movement::{dispatch_move, MoveEffect}, reachability::{Endpoint, Reachability}},
}};

/// `appConst.stationServiceFitting`.
const FITTING_SERVICE: i32 = 17;

fn refuse() -> CallError { notify_error(messages::inventory::FIT_REQUEST_INVALID) }

fn integer(value: &Value) -> Result<i64, CallError> {
    match value { Value::Int(id) if *id > 0 => Ok(*id), _ => Err(refuse()) }
}

fn boolean(value: &Value) -> Result<bool, CallError> {
    match value { Value::Bool(value) => Ok(*value), Value::Int(0) => Ok(false), Value::Int(1) => Ok(true), _ => Err(refuse()) }
}

struct Request {
    fit: ParsedFit,
    demand: BTreeMap<i32, i64>,
    source: i64,
    count: i64,
    name: Option<String>,
    low_life: bool,
}

impl Request {
    fn parse(call: &Call<'_>, station: i64) -> Result<Self, CallError> {
        if !call.args.is_empty() { return Err(refuse()); }
        let Value::Dict(kwargs) = call.kwargs else { return Err(refuse()) };
        let names = ["shipTypeID", "fitInfo", "itemLocationID", "cargoItemsByType", "fitRigs", "name", "numToFit", "itemContainerID", "preferLowServiceLife"];
        let mut seen = std::collections::BTreeSet::new();
        for (key, _) in kwargs {
            let name = key.as_text().ok_or_else(refuse)?;
            if !names.contains(&name.as_ref()) || !seen.insert(name) { return Err(refuse()); }
        }
        let required = |name| call.kwargs.get(name).ok_or_else(refuse);
        let ship_type = i32::try_from(integer(required("shipTypeID")?)?).map_err(|_| refuse())?;
        let location = integer(required("itemLocationID")?)?;
        if location != station { return Err(refuse()); }
        let count = integer(required("numToFit")?)?;
        if count > infinity_config::game().fitting.max_ships_per_request { return Err(refuse()); }
        let source = match call.kwargs.get("itemContainerID") {
            None | Some(Value::None) => station,
            Some(value) => integer(value)?,
        };
        let low_life = call.kwargs.get("preferLowServiceLife").map(boolean).transpose()?.unwrap_or(false);
        let name = Some(required("name")?.as_text().ok_or_else(refuse)?.into_owned());
        let mut fit = parsing::parse_data(0, ship_type, BTreeMap::new(), station,
            required("fitInfo")?, required("cargoItemsByType")?, required("fitRigs")?)?;
        // The client keeps the rig map but also supplies those rigs as cargo.
        // Only cargo consumes them when the fitting checkbox is off.
        if !fit.fit_rigs { fit.modules.retain(|slot| !planning::is_rig_flag(slot.flag)); }
        let mut demand = BTreeMap::new();
        for slot in &fit.modules { add(&mut demand, slot.type_id, 1)?; }
        for quantities in [&fit.cargo, &fit.drones, &fit.fighters] {
            for (&ty, &qty) in quantities { add(&mut demand, ty, qty)?; }
        }
        Ok(Self { fit, demand, source, count, name, low_life })
    }
}

fn add(map: &mut BTreeMap<i32, i64>, ty: i32, qty: i64) -> Result<(), CallError> {
    let entry = map.entry(ty).or_default();
    *entry = entry.checked_add(qty).ok_or_else(refuse)?;
    Ok(())
}

fn failed(missing: Vec<(i32, i64)>, ship: Option<i64>) -> Value {
    Value::tuple([Value::List(missing.into_iter().map(|(ty, qty)|
        Value::tuple([Value::Int(i64::from(ty)), Value::Int(qty)])).collect()),
        ship.map(Value::Int).unwrap_or(Value::None)])
}

pub(in crate::services) async fn fit_ships(c: &mut Client, call: &Call<'_>) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let station = identity.station_id.ok_or_else(refuse)?;
    let request = Arc::new(Request::parse(call, station)?);
    let station_data = c.sde.map.station(station).ok_or_else(refuse)?;
    if identity.char_id == 0 || !c.sde.industry.has_service(station_data.operation_id, FITTING_SERVICE)
        || c.sde.types.get(request.fit.ship_type_id).is_none_or(|ty|
            ty.category_id != Some(CATEGORY_SHIP) || ty.group_id == Some(GROUP_CAPSULE)) { return Err(refuse()); }
    let reach = Reachability::capture(&identity, &c.db, &c.world, None,
        &[Endpoint { location: station, flag: FLAG_HANGAR }, Endpoint { location: request.source, flag: FLAG_HANGAR }]).await?;
    let policy = OnlinePolicy::from_identity(&identity, c.notify_tx.clone())?;
    let fences = online::capture_online_fences(&c.world, &[identity.char_id]).await;
    let _economy = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let world = c.world.clone();
    let sde = c.sde.clone();
    for _ in 0..request.count {
        let result = db.transaction(
            |tx, outbox: &mut Outbox<MoveEffect>| {
                let request = request.clone();
                let (sde, reach, policy, fences) = (sde.clone(), reach.clone(), policy.clone(), fences.clone());
                Box::pin(async move {
                    let current = character_ship::current(tx, identity.char_id).await.map_err(db_err)?.ok_or_else(refuse)?;
                    if current.station != Some(station) || current.ship != identity.ship_id { return Err(refuse()); }
                    let prepared = stock::prepare(tx, &sde, &identity, &reach, station, request.source,
                        request.fit.ship_type_id, &request.demand, request.low_life).await?;
                    let stock::Prepared { hull, equipment } = match prepared {
                        Ok(prepared) => prepared,
                        Err(missing) => return Ok(Some(failed(missing, None))),
                    };
                    let split = hull.quantity > 1;
                    let remaining = if split { hull.quantity - 1 } else { 0 };
                    let sources = BTreeMap::from([(hull.item_id, (hull.clone(), Some(remaining)))]);
                    let ship = super::ship::assemble_prepared(tx, &sde, outbox, identity.char_id,
                        &sources, vec![(hull.item_id, split)], &request.name).await?
                        .into_iter().next().ok_or_else(refuse)?;
                    let mut parsed = request.fit.clone();
                    parsed.ship_id = ship;
                    parsed.candidates = stock::take(tx, &sde, outbox, identity.char_id, station, equipment).await?;
                    // Assembly and stock movement use the same managed transaction.
                    let (missing, _) = application::fit(tx, &sde, outbox, &parsed, identity.char_id, station,
                        &policy, &fences, false, &Settlement::default(), true).await?;
                    Ok((!missing.is_empty()).then(|| failed(missing, Some(ship))))
                })
            },
            |value, outbox| { let c = &*c; let world = &world; async move {
                dispatch_move(value, outbox, world, |n| online::dispatch_notification(n, world, &c.notify_tx, Some(identity.char_id)))
            } },
        ).await?;
        if let Some(result) = result { return Ok(result); }
    }
    Ok(Value::None)
}

#[cfg(all(test, feature = "tests-ships", feature = "tests-inventory"))]
mod tests;
