//! Exploration scanning mechanics.
//! Shared exploration state and data sources are documented in the parent module.
//! Unresolved scan results use the configured uncertainty floor.
//! First signature resolutions journal facts atomically with scan records, using locked site
//! data and session context; partial scans and anomalies do not produce resolution facts.
//! GM /overlayrefresh resends the already-loaded tracker to the calling
//! connection only (the third OnSignalTrackerFullState argument tells the
//! client to drop sites no longer present); it never loads, generates or
//! expires sites and changes no scan authorization.
//! Probe recovery admits only a pilot in space aboard the current non-capsule
//! ship and returns only that pilot's unexpired probes in the current system;
//! distance to the probes is not checked.
//! ConeScan caps the requested range by the ship's effective directional scan
//! range (client directionalScanUtil.py).
//! Directional and combat-probe ship/deployable results consult the actor's
//! active scan-blocker query; signatures and anomalies are not inhibited.
//! Combat targets use the same probe coverage/deviation model as sites, with
//! live signature radius and sensor strength determining target scan ease.

use infinity_core::time::{filetime_now};
use super::*;

/// Client dogma.const attributeProbeCanScanShips; supplied by combat probe SDE.
const ATTR_PROBE_CAN_SCAN_SHIPS: i32 = 1413;
/// Client probescanning.const probeScanGroupShips / probeScanGroupDeployable.
const SCAN_GROUP_SHIPS: i64 = 4;
const SCAN_GROUP_DEPLOYABLES: i64 = 12;
/// Server combat-target model: sensor/signature ratio converts to required strength.
const COMBAT_SENSOR_STRENGTH_FACTOR: f64 = 20.0;
/// Server combat-target model: minimum required probe strength.
const COMBAT_MIN_SCAN_STRENGTH: f64 = 0.25;

/// Deployment clearance includes undiscovered wormholes without published balls.
/// The deployment boundary first loads this system's exploration catalogue.
pub(crate) fn wormhole_within(system: i64, position: V3, range: f64) -> bool {
    state().sites.values().any(|site| site.system == system && site.wormhole.as_ref()
        .is_some_and(|wormhole| dist(site.pos, position) - f64::from(wormhole_ball(site, wormhole).radius) < range))
}

#[derive(Clone)]
pub(super) struct ResolvedSignature {
    id: i64, system: i64, target: String, strength_attr: i64,
}

impl From<&Site> for ResolvedSignature {
    fn from(site: &Site) -> Self {
        Self { id: site.id, system: site.system, target: site.target.clone(), strength_attr: site.strength_attr }
    }
}

/// Resolve only current signature rows and publish authorization after commit.
pub(super) async fn complete_scans(db: &Db, char_id: i64, sites: &[ResolvedSignature], context: &FactContext) -> Result<(), CallError> {
    let mut sites = sites.to_vec();
    sites.sort_by_key(|site| site.id);
    sites.dedup_by_key(|site| site.id);
    if sites.is_empty() { return Ok(()); }
    let sites = Arc::new(sites);
    loop {
    let mut context = context.clone();
    let org = infinity_storage::dao::characters::members::organization(db, char_id).await.map_err(db_err)?;
    context.corporation_id = org.as_ref().map(|o| o.corporation_id);
    context.alliance_id = org.and_then(|o| o.alliance_id);
    let result = db.transaction::<_, _, crate::services::projects::Error, Outbox<()>, _, _, _>(|tx, outbox| {
        let sites = Arc::clone(&sites);
        let mut context = context.clone();
        Box::pin(async move {
            let corporations: Vec<_> = context.corporation_id.into_iter().collect();
            infinity_storage::dao::projects::admission::source(tx, &corporations, &[char_id]).await?;
            let org = infinity_storage::dao::characters::members::organization(tx, char_id).await?;
            if org.as_ref().map(|o| o.corporation_id) != context.corporation_id || org.as_ref().and_then(|o| o.alliance_id) != context.alliance_id {
                return Err(crate::services::projects::Error::Conflict);
            }
            if let Some(ship) = context.ship_id {
                context.ship_type_id = infinity_storage::dao::items::loading::load_items(tx, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.map_err(db_err)?.first().map(|item| item.type_id);
            }
            let mut committed = Vec::new();
            for candidate in sites.iter() {
                let Some(site) = infinity_storage::dao::exploration::lock_site(tx, candidate.id).await.map_err(db_err)? else {
                    return Err(CallError::Internal(anyhow::anyhow!("resolved site no longer exists")).into());
                };
                if site.kind != 1 || site.system != candidate.system || site.target != candidate.target || site.strength_attr != candidate.strength_attr {
                    return Err(CallError::Internal(anyhow::anyhow!("resolved site no longer matches")).into());
                }
                if infinity_storage::dao::exploration::mark_scanned(tx, char_id, site.id).await.map_err(db_err)? {
                    let mut fact = context.clone();
                    fact.system_id = Some(site.system);
                    outbox.event(crate::lua::events::GameEvent::SignatureResolved {
                        char_id, site_id: site.id, signature_id: site.target, signature_type: site.strength_attr,
                        archetype: site.archetype, dungeon_type: site.dungeon_id, occurred_at: filetime_now(), context: fact,
                    });
                }
                committed.push(site.id);
            }
            Ok(committed)
        })
    }, |ids, _: Outbox<()>| async move { Ok(ids) }).await;
    match result {
        Ok(committed) => {
            state().scanned.extend(committed.into_iter().map(|id| (char_id, id)));
            return Ok(());
        }
        Err(crate::services::projects::Error::Conflict) => continue,
        Err(error) => return Err(error.into()),
    }
    }
}


// ---------------------------------------------------------------- the sensor overlay

pub(super) fn anomaly_info(s: &Site) -> Value {
    keyval([
        ("position", pos_value(s.pos)),
        ("targetID", Value::str(&s.target)),
        ("difficulty", Value::Int(s.difficulty.max(1))),
        ("dungeonID", s.dungeon_id.map(Value::Int).unwrap_or(Value::None)),
        ("archetypeID", s.archetype.map(Value::Int).unwrap_or(Value::None)),
        ("siteID", Value::Int(s.id)),
        ("instanceID", Value::Int(s.id)),
        ("dungeonNameID", s.name_id.map(Value::Int).unwrap_or(Value::None)),
        ("factionID", s.faction.map(Value::Int).unwrap_or(Value::None)),
        ("scanStrengthAttribute", Value::Int(s.strength_attr)),
        ("allowedTypes", Value::list([])),
        ("entryObjectTypeID", Value::None),
        ("solarSystemID", Value::Int(s.system)),
    ])
}

pub(super) fn signature_info(s: &Site) -> Value {
    keyval([
        ("position", pos_value(s.overlay_pos)),
        ("targetID", Value::str(&s.target)),
        ("difficulty", Value::Int(s.difficulty.max(1))),
        ("dungeonID", Value::None),
        ("archetypeID", Value::None),
        ("deviation", Value::Float(s.deviation)),
    ])
}

pub(super) fn full_state(system: i64) -> Value {
    let sites = system_sites(system);
    let of = |kind: Kind, info: fn(&Site) -> Value| {
        Value::Dict(sites.iter().filter(|s| s.kind == kind).map(|s| (Value::Int(s.id), info(s))).collect())
    };
    Value::tuple([of(Kind::Anomaly, anomaly_info), of(Kind::Signature, signature_info), Value::Dict(vec![]), Value::Dict(vec![])])
}

/// GM /overlayrefresh (services/slash): resend this connection's already-loaded
/// tracker so the client drops sites no longer there (shouldRemoveOldSites,
/// sensorSuiteService.py:502-527). Unlike SignalTrackerRegister it never loads,
/// generates or expires anything and touches no scan state.
pub(super) fn refresh_overlay(c: &mut Client) -> Result<String, CallError> {
    if c.session.int("charid").is_none_or(|id| id <= 0) {
        return Err(gm_error(messages::gm::GM_ARGS_NO_CHARACTER));
    }
    let Some(system) = c.session.int("solarsystemid").filter(|id| *id > 0) else {
        return Err(gm_error(messages::gm::GM_OVERLAY_SPACE_REQUIRED));
    };
    if !state().loaded.contains(&system) {
        return Err(gm_error(messages::gm::GM_OVERLAY_NOT_READY));
    }
    c.notify("OnSignalTrackerFullState", vec![Value::Int(system), full_state(system), Value::Bool(true)]);
    Ok(messages::gm::GM_OVERLAY_REFRESHED.into())
}

/// Tell every pilot in `system` about sites that came or went.
pub(super) async fn broadcast_sites(world: &World, system: i64, added: &[Site], removed: &[Site]) {
    let pilots: Vec<i64> = world.with(system, |s| s.pilots().filter_map(|b| b.char_id).collect()).await.unwrap_or_default();
    for (kind, event, info) in [
        (Kind::Anomaly, "OnSignalTrackerAnomalyUpdate", anomaly_info as fn(&Site) -> Value),
        (Kind::Signature, "OnSignalTrackerSignatureUpdate", signature_info),
    ] {
        let add: Vec<(Value, Value)> = added.iter().filter(|s| s.kind == kind).map(|s| (Value::Int(s.id), info(s))).collect();
        let gone: Vec<Value> = removed.iter().filter(|s| s.kind == kind).map(|s| Value::Int(s.id)).collect();
        if add.is_empty() && gone.is_empty() {
            continue;
        }
        for ch in &pilots {
            world.notify_pilot(*ch, event, vec![Value::Int(system), Value::Dict(add.clone()), Value::list(gone.clone())]);
        }
    }
}

// ---------------------------------------------------------------- probes

pub(super) fn probe_value(id: i64, p: &Probe) -> Value {
    keyval([
        ("probeID", Value::Int(id)),
        ("typeID", Value::Int(p.type_id as i64)),
        ("pos", pos_value(p.pos)),
        ("destination", pos_value(p.pos)),
        ("expiry", Value::Int(p.expiry)),
        ("scanBonuses", scan_bonuses_value(&p.bonuses)),
    ])
}
/// Field of a KeyVal (or dict) sent back by the client.
pub(super) fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Instance(_, state) => state.get(key),
        Value::Reduce { data, dict, .. } | Value::NewObj { data, dict, .. } => data
            .items()
            .and_then(|d| d.get(2))
            .and_then(|s| s.get(key))
            .or_else(|| dict.iter().find(|(k, _)| k.as_text().is_some_and(|t| t == key)).map(|(_, v)| v)),
        other => other.get(key),
    }
}

pub(super) fn as_pos(v: Option<&Value>) -> Option<infinity_core::vector::V3> {
    let items = v?.items()?;
    match items {
        [x, y, z] => Some([x.as_float()?, y.as_float()?, z.as_float()?]),
        _ => None,
    }
}

/// How well a set of covering probes resolves a site: each contributes its
/// effective strength over its scan range; the result sphere comes from the
/// tightest covering probe's range scaled by its effective deviation per
/// metre of range. Returns (certainty, spread_m).
pub(super) fn certainty(site: &Site, probes: &[ScanningProbe]) -> (f64, f64) {
    certainty_at(site.pos, site.ease, probes)
}

fn certainty_at(pos: V3, ease: f64, probes: &[ScanningProbe]) -> (f64, f64) {
    let mut signal = 0.0;
    let mut covering = 0;
    let mut tightest = f64::MAX;
    for p in probes {
        let d = dist(p.pos, pos);
        if d > p.range {
            continue;
        }
        covering += 1;
        tightest = tightest.min(p.range * p.deviation_per_range);
        // Strength halves with each doubling of range beyond 0.25 AU, and fades toward
        // the edge of the probe's sphere.
        let falloff = 1.0 - (d / p.range).powi(2) * 0.5;
        signal += p.strength * (0.25 * AU / p.range).min(1.0) * falloff;
    }
    if covering == 0 {
        return (0.0, 0.0);
    }
    // One probe gives a sphere, two a circle, three a pair of points: only four or more
    // pin a site down.
    let cap = [0.0, 0.24, 0.49, 0.74, 1.0][covering.min(4)];
    let c = (signal * ease / CERTAINTY_DIVISOR).min(cap);
    (if c >= 0.999 { 1.0 } else { c }, tightest)
}

pub(super) fn result_value(s: &Site, certainty: f64, spread: f64) -> Value {
    let anomaly = s.kind == Kind::Anomaly;
    let perfect = certainty >= 1.0;
    let mut f: Vec<(&str, Value)> = vec![
        ("id", Value::str(&s.target)),
        ("scanGroupID", Value::Int(if anomaly { SCAN_GROUP_ANOMALIES } else { SCAN_GROUP_SIGNATURES })),
        ("certainty", Value::Float(certainty)),
        ("itemID", Value::None),
    ];
    if perfect {
        f.push(("data", pos_value(s.pos)));
        f.push(("pos", pos_value(s.pos)));
    } else {
        // A sphere of uncertainty around a guess near the site.
        let radius = (spread * (1.0 - certainty)).max(infinity_config::game().exploration.scan_uncertainty_floor_m);
        f.push(("data", Value::Float(radius)));
        f.push(("pos", pos_value(offset(s.pos, rand01() * radius * 0.5))));
    }
    if certainty >= 0.25 {
        f.push(("groupID", Value::Int(if anomaly { GROUP_COSMIC_ANOMALY } else { GROUP_COSMIC_SIGNATURE })));
        f.push(("strengthAttributeID", Value::Int(s.strength_attr)));
        f.push(("difficulty", Value::Int(s.difficulty.max(1))));
    }
    if certainty >= 0.75 {
        f.push(("typeID", s.wormhole.as_ref().map(|w| Value::Int(w.type_id as i64)).unwrap_or(Value::None)));
        f.push(("dungeonID", s.dungeon_id.map(Value::Int).unwrap_or(Value::None)));
        f.push(("dungeonNameID", s.name_id.map(Value::Int).unwrap_or(Value::None)));
        f.push(("archetypeID", s.archetype.map(Value::Int).unwrap_or(Value::None)));
        f.push(("factionID", s.faction.map(Value::Int).unwrap_or(Value::None)));
    }
    keyval(f)
}

/// Called inside the actor at scan completion, never from a database snapshot.
fn combat_results(s: &crate::space::System, sde: &Sde, ship: i64, probes: &[ScanningProbe]) -> Vec<(String, Value)> {
    use infinity_core::consts::{CATEGORY_DEPLOYABLE, CATEGORY_SHIP, dogma::*};
    if probes.is_empty() {
        return Vec::new();
    }
    s.balls().filter_map(|ball| {
        if ball.id == ship || ball.cloak != 0 || s.scan_blocked(ball.id) {
            return None;
        }
        let ty = sde.types.get(ball.type_id)?;
        let scan_group = match ty.category_id {
            Some(CATEGORY_SHIP) => SCAN_GROUP_SHIPS,
            Some(CATEGORY_DEPLOYABLE) => SCAN_GROUP_DEPLOYABLES,
            _ => return None,
        };
        let pos = ball.position_at(s.now_ms());
        let sensors = s.resident_fit(ball.id, |fit, _| {
            [ATTR_SCAN_RADAR_STRENGTH, ATTR_SCAN_LADAR_STRENGTH,
                ATTR_SCAN_MAGNETOMETRIC_STRENGTH, ATTR_SCAN_GRAVIMETRIC_STRENGTH]
                .into_iter().map(|attr| fit.dogma.value(infinity_dogma::Key::Ship, attr)).fold(1.0, f64::max)
        }).unwrap_or_else(|| {
            [ATTR_SCAN_RADAR_STRENGTH, ATTR_SCAN_LADAR_STRENGTH,
                ATTR_SCAN_MAGNETOMETRIC_STRENGTH, ATTR_SCAN_GRAVIMETRIC_STRENGTH]
                .into_iter().filter_map(|attr| sde.types.attribute(ball.type_id, attr)).fold(1.0, f64::max)
        });
        let signature = ball.signature_radius
            .or_else(|| sde.types.attribute(ball.type_id, ATTR_SIGNATURE_RADIUS))
            .unwrap_or(f64::from(ball.radius)).max(1.0);
        let required = (sensors / signature * COMBAT_SENSOR_STRENGTH_FACTOR).max(COMBAT_MIN_SCAN_STRENGTH);
        let (certainty, spread) = certainty_at(pos, CERTAINTY_DIVISOR / required, probes);
        if certainty <= 0.0 {
            return None;
        }
        let target = ball.id.to_string();
        let mut fields = vec![
            ("id", Value::Int(ball.id)), ("itemID", Value::Int(ball.id)),
            ("scanGroupID", Value::Int(scan_group)), ("certainty", Value::Float(certainty)),
            ("strengthAttributeID", Value::Int(0)), ("difficulty", Value::Int(1)),
        ];
        if certainty >= 1.0 {
            fields.extend([("data", pos_value(pos)), ("pos", pos_value(pos))]);
        } else {
            let radius = (spread * (1.0 - certainty)).max(infinity_config::game().exploration.scan_uncertainty_floor_m);
            fields.extend([("data", Value::Float(radius)), ("pos", pos_value(offset(pos, rand01() * radius * 0.5)))]);
        }
        if certainty >= 0.25 {
            fields.push(("groupID", ty.group_id.map_or(Value::None, |id| Value::Int(i64::from(id)))));
        }
        if certainty >= 0.75 {
            fields.push(("typeID", Value::Int(i64::from(ball.type_id))));
        }
        Some((target, keyval(fields)))
    }).collect()
}

/// bound scanMgr.RequestScans(probes): move the probes to their destinations, scan, report.
/// Strength, deviation and scan time come from the pilot's resident fit; a
/// session without a ship fit or an online probe launcher is refused before
/// any probe moves (SPACE_REQUIRED / ScnNoLauncher).
pub(super) async fn request_scans(c: &mut Client, call: &Call<'_>) -> CallResult {
    let (Some(system), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("charid")) else { return Ok(Value::None) };
    let Some(ship) = c.session.int("shipid") else {
        return Err(notify_error(messages::exploration::SPACE_REQUIRED));
    };
    ensure_loaded(&c.db, &c.world, system).await?;
    // (probeID, destination, range)
    let mut moved = vec![];
    if let Some(Value::Dict(probes)) = call.args.first() {
        for (k, p) in probes {
            let Some(id) = k.as_int() else { continue };
            let Some(dest) = as_pos(field(p, "destination")).or_else(|| as_pos(field(p, "pos"))) else { continue };
            let range = field(p, "scanRange").and_then(|v| v.as_float()).unwrap_or(8.0 * AU);
            moved.push((id, dest, range));
        }
    }
    let now = filetime_now();
    // The probe types this scan moves (deduplicated), for the fit evaluation.
    let mut types = Vec::new();
    {
        let st = state();
        for &(id, _, _) in &moved {
            let Some(p) = st.probes.get(&id).filter(|p| p.char_id == char_id && p.system == system && p.expiry > now) else { continue };
            if !types.contains(&p.type_id) {
                types.push(p.type_id);
            }
        }
    }
    let inputs = c.world.with(system, move |s| s.with_combat_fit(ship, |fit, _, _| scan_inputs(&fit.dogma, &types)))
        .await
        .flatten()
        .ok_or_else(|| notify_error(messages::exploration::SPACE_REQUIRED))??;
    let mut scanning = vec![];
    let mut combat_scanning = vec![];
    let mut probe_ids = vec![];
    {
        let mut st = state();
        st.probes.retain(|_, p| p.expiry > now);
        for &(id, dest, range) in &moved {
            let Some(p) = st.probes.get_mut(&id).filter(|p| p.char_id == char_id && p.system == system) else { continue };
            let Some(t) = inputs.types.iter().find(|t| t.type_id == p.type_id) else { continue };
            p.pos = dest;
            let probe = ScanningProbe { pos: dest, range, strength: t.strength, deviation_per_range: t.deviation_per_range };
            if c.sde.types.attribute(p.type_id, ATTR_PROBE_CAN_SCAN_SHIPS).unwrap_or(0.0) > 0.0 {
                combat_scanning.push(ScanningProbe { ..probe });
            }
            scanning.push(probe);
            probe_ids.push((id, probe_value(id, p)));
        }
    }
    let sent = Value::Dict(probe_ids.iter().map(|(id, v)| (Value::Int(*id), v.clone())).collect());
    c.notify("OnSystemScanStarted", vec![Value::Int(now), Value::Int(inputs.scan_ms as i64), sent]);
    let ids: Vec<i64> = probe_ids.iter().map(|(id, _)| *id).collect();
    let (world, db) = (c.world.clone(), c.db.clone());
    let sde = c.world.sde().clone();
    let context = fact_context(c, FactOrigin::Natural);
    tokio::spawn(async move {
        if !world.after(system, inputs.scan_ms as u64).await {
            return;
        }
        let job_world = world.clone();
        world.post(system, move |s| s.defer(async move {
        let sites = system_sites(system);
        let mut candidates = vec![];
        let mut complete = vec![];
        for s in &sites {
            // Anomalies and already authorized signatures are exact without probes.
            let known = if s.kind == Kind::Anomaly {
                true
            } else {
                match is_scanned(&db, char_id, s.id).await {
                    Ok(known) => known,
                    Err(e) => {
                        warn!(target: "infinity_server::services::exploration::scanning", "reading scan authorization for {}: {}", s.target, err_text(e));
                        continue;
                    }
                }
            };
            let (c, spread) = if known {
                (1.0, 0.0)
            } else if scanning.is_empty() {
                (0.01, s.deviation)
            } else {
                certainty(s, &scanning)
            };
            if c <= 0.0 {
                continue;
            }
            let newly_complete = !known && c >= 1.0 && s.kind == Kind::Signature;
            if newly_complete {
                complete.push(ResolvedSignature::from(s));
            }
            candidates.push((s, c, spread, newly_complete));
        }
        let committed = match complete_scans(&db, char_id, &complete, &context).await {
            Ok(()) => true,
            Err(e) => {
                warn!(target: "infinity_server::services::exploration::scanning", "scan completion failed: {}", err_text(e));
                false
            }
        };
        let mut results = vec![];
        let mut reported = HashSet::new();
        for (s, c, spread, newly_complete) in candidates {
            if newly_complete && !committed {
                continue;
            }
            reported.insert(s.target.clone());
            results.push(result_value(s, c, spread));
        }
        let targets = job_world.with(system, move |actor| combat_results(actor, &sde, ship, &combat_scanning)).await.unwrap_or_default();
        for (target, value) in targets {
            reported.insert(target);
            results.push(value);
        }
        let absent: Vec<Value> = {
            let mut st = state();
            let before = st.reported.insert((char_id, system), reported.clone()).unwrap_or_default();
            before.difference(&reported).map(|target| {
                target.parse::<i64>().map_or_else(|_| Value::str(target), Value::Int)
            }).collect()
        };
        job_world.notify_pilot(
            char_id,
            "OnSystemScanStopped",
            vec![Value::list(ids.into_iter().map(Value::Int)), Value::List(results), Value::List(absent)],
        );
        }));
    });
    Ok(Value::None)
}

/// bound scanMgr.RecoverProbes(probeIDs) -> recovered probe IDs; they return to cargo.
pub(super) async fn recover_probes(c: &mut Client, call: &Call<'_>, destroy: bool) -> CallResult {
    let (ship, char_id, system) = (c.session.int("shipid"), c.session.int("charid"), c.session.int("solarsystemid"));
    // Recovery requires the pilot in space aboard its current ship: an explicit
    // solarsystemid (docked sessions keep solarsystemid2) and no station.
    if !destroy && (ship.is_none() || char_id.is_none() || system.is_none() || c.session.int("stationid").is_some()) {
        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let (Some(ship), Some(char_id)) = (ship, char_id) else { return Ok(Value::list([])) };
    let ships: Vec<_> = system.filter(|_| !destroy).map(|system| (system, ship)).into_iter().collect();
    let armed = crate::services::combat::loaded::LoadedHolds::arm(
        &c.world, &ships, notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION),
    ).await?;
    let _lock = infinity_economy::market::lock().await;
    let _ship_guard = if ships.is_empty() { None } else { Some(c.world.lock_ship(ship).await) };
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(
        &c.world, armed, notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION),
    ).await?;
    let ids = value_ids(call.args.first());
    let mut back: HashMap<(i32, Option<i64>), i64> = HashMap::new();
    let mut done = vec![];
    let mut recovered_by_system: HashMap<i64, Vec<i64>> = HashMap::new();
    {
        let st = state();
        let snapshot_now = filetime_now();
        for id in ids {
            if let Some(p) = st.probes.get(&id).filter(|p| p.char_id == char_id && p.expiry > snapshot_now && (destroy || Some(p.system) == system)) {
                if done.contains(&id) { continue; }
                *back.entry((p.type_id, p.binding_owner)).or_default() += 1;
                recovered_by_system.entry(p.system).or_default().push(id);
                done.push(id);
            }
        }
        // A concurrent expiry sweep only removes memory, never creates an item.
        // The admitted snapshot deposits once; the recovery lock prevents duplicates.
    }
    if !destroy {
        let db = c.db.clone();
        let sde = c.sde.clone();
        let committed_ids = done.clone();
        let identity = infinity_service::identity::Identity { station_id: None, system_id: system, ..infinity_service::identity::Identity::from_session(&c.session) };
        let settlement = holds.settlement();
        let world = c.world.clone();
        holds.may_execute();
        let dispatch_client_ref = &mut *c;
        let result = db.transaction(
            |tx, outbox| {
                let sde = sde.clone();
                let back = back.clone();
                let settlement = settlement.clone();
                Box::pin(async move {
                    let hull = crate::services::ship::transport::station::lock_hull(tx, &sde, &identity, None).await
                        .map_err(|e| match e { CallError::User { .. } => notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION), e => e })?;
                    settlement.settle_in(tx, outbox).await?;
                    if !back.is_empty() { settlement.refresh_cargo_on_commit(outbox); }
                    if crate::services::ship::loss::medical::is_capsule(&sde, hull.type_id) {
                        return Err(notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
                    }
                    let destination = crate::services::inventory::destination::Destination::owned(char_id, ship, FLAG_CARGO);
                    for ((type_id, binding_owner), n) in back {
                        crate::services::items::deposit_held(tx, &sde, outbox, &destination, type_id, n, ship, None, crate::services::inventory::hold_storage::CapacitySource::Current, binding_owner).await?;
                    }
                    Ok(())
                })
            },
            |value, outbox| async move {
                {
                    let mut st = state();
                    for id in &committed_ids { st.probes.remove(id); }
                }
                dispatch_client(value, outbox, dispatch_client_ref)
            },
        ).await;
        holds.finish(&db, &world, result, &[]).await?;
    }
    if destroy {
        let mut st = state();
        for id in &done { st.probes.remove(id); }
    }
    for (system, gone) in recovered_by_system {
        if destroy {
            for id in gone {
                c.world.notify_pilot(char_id, "OnRemoveProbe", vec![Value::Int(id)]);
            }
        } else {
            c.world.schedule(system, PROBE_RECOVERY_DELAY_MS, move |s| {
                for id in gone {
                    s.notify_pilot(char_id, "OnRemoveProbe", vec![Value::Int(id)]);
                }
            });
        }
    }
    Ok(Value::list(done.into_iter().map(Value::Int)))
}

/// bound scanMgr.ConeScan(angle, range, x, y, z): everything in the cone, by type.
/// The requested range is capped by the ship's effective directional scan range.
pub(super) async fn cone_scan(c: &mut Client, call: &Call<'_>) -> CallResult {
    let n = |i: usize| call.args.get(i).and_then(|v| v.as_float()).unwrap_or(0.0);
    let (angle, range, dir) = (n(0), n(1), [n(2), n(3), n(4)]);
    let (Some(system), Some(ship)) = (c.session.int("solarsystemid"), c.session.int("shipid")) else { return Ok(Value::list([])) };
    let Some(hits) = c.world.with(system, move |s| {
        let max = s.with_combat_fit(ship, |fit, _, _| fit.dogma.value(infinity_dogma::Key::Ship, infinity_core::consts::dogma::ATTR_MAX_DIRECTIONAL_SCAN_RANGE))?;
        let range = range.min(max);
        let me = s.sample_position(ship)?;
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(CONE_DIRECTION_MIN_LENGTH);
        let half = (angle / CONE_HALF_ANGLE_DIVISOR).min(std::f64::consts::PI);
        let mut hits = vec![];
        for b in s.balls() {
            if b.id == ship || b.cloak != 0 || s.scan_blocked(b.id) {
                continue;
            }
            let pos = b.position_at(s.now_ms());
            let v = [pos[0] - me[0], pos[1] - me[1], pos[2] - me[2]];
            let d = dist(pos, me);
            if d > range || d < 1.0 {
                continue;
            }
            let cos = (v[0] * dir[0] + v[1] * dir[1] + v[2] * dir[2]) / (d * len);
            if half < std::f64::consts::PI && cos.clamp(-1.0, 1.0).acos() > half {
                continue;
            }
            hits.push((b.id, b.type_id));
        }
        Some(hits)
    }).await.flatten() else { return Ok(Value::list([])) };
    let groups: HashMap<i32, i64> = hits.iter().filter_map(|&(_, id)| {
        c.world.sde().types.get(id).map(|t| (id, i64::from(t.group_id.unwrap_or(0))))
    }).collect();
    Ok(Value::List(
        hits.into_iter()
            .map(|(id, t)| keyval([("id", Value::Int(id)), ("typeID", Value::Int(t as i64)), ("groupID", Value::Int(groups.get(&t).copied().unwrap_or(0)))]))
            .collect(),
    ))
}

#[cfg(all(test, feature = "tests-content"))] mod tests;
