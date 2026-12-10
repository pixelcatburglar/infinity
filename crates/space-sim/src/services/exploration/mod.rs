//! Exploration: cosmic anomalies and signatures, the sensor overlay, probe and
//! directional scanning, and wormholes.
//!
//! Layouts, NPC waves, gate routes, containers and resources come from immutable
//! authored exploration packages. A site pins its content version in
//! `game.exploration_sites`; exported layouts and explicitly authored existing-server
//! layouts share one compiler and runtime owner. Rooms activate on actual warp
//! exit. Actor-owned deadspace envelopes are restored before cold publication
//! independently of the process-level site index. Wormholes serialize each
//! connection through the ship-transfer checkpoint: effective resident fitted
//! mass, both endpoint budgets or collapse, and ship/character location commit
//! together. Expiry and cold endpoint publication use the same connection gate.
//! Polarization, endpoint slims and scanner removals publish only after commit;
//! polarization remains transient across restart. Wormhole mass regeneration
//! is not modeled. Unfinished NPC groups may sleep in process;
//! their wave callbacks survive without replaying already-started encounters.
//! Activity dungeons retain their UUID, room admission, complete wave plans and
//! committed dead identities in the instance ledger. Their ordinary loot draw
//! and authored boss loot share the real death transaction and persistent debris
//! authority; they never enter generic random site replacement.
//! A belt's or combat site's surviving rat group is marked at spawn so a
//! proven-quiescent system unload may hold it in the process-local NPC sleep
//! store and restore it on the next cold load; other NPC groups stay strict
//! unload blockers.
//! Only actual full-route arrivals at these distributed dungeon sites increment
//! the legacy distribution-site statistic, independently for each fleet member.
//! Internal room gates, mission destinations and wormholes are not that source.
//!
//! Static placement and generation use the shared startup SDE. Sites are stored in
//! `game.exploration_sites`;
//! memory holds the systems loaded since startup. Wormholes and spawned containers are put
//! back in space when their system is loaded again. Startup moves legacy exploration and
//! mission sites out of planets, along with exploration overlays and asteroids.
//! A container is opened only by a durable first-claim update; ordinary site saves
//! preserve previously claimed containers. Successful hackers are retained on the
//! site row in that same transaction. Only all-required-container success publishes
//! a whole-site completion; visitors and unsuccessful attempts receive no credit.
//! Mining arrivals commit their asteroid
//! field before saving the site; failed site saves release the transient reservation.
//! Per-character signature completion persists in `game.exploration_scanned`; QA
//! selected scans share this authorization. Probe and scan timing, recovery, site
//! respawns and warp-exit callbacks are transient; pending work does not survive restart.
//! Probe charges are consumed atomically before transient probes are created.
//! Loaded probe bindings survive launch in transient probe state and are restored
//! to separate cargo stacks on recovery.
//! Probe origins, directional scans and wormhole range use actor-time sampled positions.
//! Probe strength, deviation and scan time come from the pilot's resident fit
//! at scan time; the launch-time module and hull breakdown on OnNewProbe is
//! display data.
//!
//! Client scan consumers: `eve/client/script/parklife/scanSvc.py:193-198,253-260`,
//! `eve/client/script/parklife/directionalScanSvc.py:46-49`, and
//! `eve/client/script/parklife/sensorSuiteService.py:502-504`.
//! Protocol:
//! - scanMgr.SignalTrackerRegister() -> OnSignalTrackerFullState(systemID, (anomalies,
//!   signatures, staticSites, structures)); bound scanMgr.GetFullState() returns the tuple.
//! - dogmaIM.LaunchProbes(launcherID, count) -> OnNewProbe(probe) per probe.
//! - bound scanMgr.RequestScans(probes | None) -> OnSystemScanStarted(start, ms, probes),
//!   then OnSystemScanStopped(probeIDs, results, absentTargetIDs).
//! - bound scanMgr.QAScanSites((targetID, ...)) -> selected full-certainty results for QA.
//! - bound scanMgr.ConeScan(angle, range, x, y, z) -> [record(id, typeID, groupID)].
//! - beyonce.CmdWarpToStuff('scan', targetID); wormholeMgr.WormholeJump(wormholeID).
//! GM slash diagnostics: `/sigscan` aliases `/scanall` and `/sigs` aliases
//! `/sites`; the site list names real site IDs and content classes and is capped
//! at 50 rows. `/overlayrefresh` resends the system's already-loaded tracker to
//! the caller only (OnSignalTrackerFullState with the remove-old-sites flag);
//! it requires space and a loaded tracker and never loads, generates or expires
//! sites or changes scan authorization.
//! `ui/inflight/dungeoneditor.py` browses the named resident SDE dungeon
//! catalogue, archetype titles and resolvable factions without changing generation.
//! Editor rooms, palette, editing and play/save operations are not provided.

mod scan_mgr;
pub(super) mod dungeon;
pub(crate) mod wormhole_mgr;
pub(crate) mod generation;
pub(crate) mod scanning;
mod probe_attributes;
pub(crate) mod sites;
pub(crate) mod upgrades;
mod landing;
mod persistence;
use persistence::*;
pub(crate) mod dungeons;

use generation::*;
use scanning::*;
use probe_attributes::*;
use sites::*;

use super::{off_surface, rand01, rand_dir}; use infinity_service::call::{db_err, notify_error, value_ids, Call, CallError, CallResult}; use infinity_service::values::keyval;
use crate::client::{Client};
use infinity_core::time::filetime_now;
use infinity_core::consts::{dogma::ATTR_EXPLOSION_DELAY, AU, FACTION_AMARR, FACTION_ANGEL_CARTEL, FACTION_CALDARI, FACTION_GALLENTE, FACTION_GURISTAS, FACTION_MINMATAR, FILETIME_SECOND, FLAG_CARGO, GROUP_ASTEROID_BELT, GROUP_PLANET};
use crate::db::Db;
use infinity_storage::Executor;
use crate::db::outbox::{dispatch_client, Effect, Outbox};
use infinity_core::messages;
use infinity_sde::Sde;
use crate::lua::events::resources::{HackKind}; use infinity_service::facts::{FactContext, FactOrigin};
use infinity_dogma::PERCENT_SCALE;
use crate::space::{dist, kg_to_tonnes, Ball, World, MODE_RIGID};
use infinity_core::vector::V3;
use infinity_core::time::seconds_to_ms;
use marshal::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use tracing::{info, warn};
crate::progress::leaf_effect!(Vec<(Site, Site)>);

pub(super) fn fact_context(c: &Client, origin: FactOrigin) -> FactContext {
    FactContext {
        corporation_id: None, alliance_id: None, faction_id: None,
        ship_id: c.session.int("shipid").filter(|id| *id > 0), ship_type_id: None,
        system_id: c.session.int("solarsystemid").filter(|id| *id > 0), station_id: c.session.int("stationid").filter(|id| *id > 0), origin,
    }
}

const GROUP_COSMIC_SIGNATURE: i64 = 502;
/// Design policy: legacy sites closer than this to a planet's surface are moved (m).
const SITE_REPAIR_CLEARANCE: f64 = 1_000_000.0;
const GROUP_COSMIC_ANOMALY: i64 = 885;
// probescanning.const scan groups
const SCAN_GROUP_SIGNATURES: i64 = 3;
const SCAN_GROUP_ANOMALIES: i64 = 8;
// Site kinds by the scan strength attribute that finds them (probescanning.explorationSites).
const STRENGTH_RADAR: i64 = 208;
const STRENGTH_LADAR: i64 = 209;
const STRENGTH_MAGNETOMETRIC: i64 = 210;
const STRENGTH_GRAVIMETRIC: i64 = 211;
const STRENGTH_ALL: i64 = 1136;
const STRENGTH_WORMHOLE: i64 = 1908;
/// SDE dungeon archetype IDs retained by the existing generation policy.
const ARCHETYPE_COMBAT: i64 = 24;
const ARCHETYPE_RELIC: i64 = 44;
const ARCHETYPE_DATA: i64 = 45;
const ARCHETYPE_ORE: i64 = 27;
const ARCHETYPE_ICE: i64 = 28;
const ARCHETYPE_GAS: i64 = 30;
const TYPE_K162: i32 = 30831;
const ATTR_WH_TARGET_CLASS: i32 = 1381;
const ATTR_WH_LIFE_MINUTES: i32 = 1382;
const ATTR_WH_MASS: i32 = 1383;
const ATTR_WH_JUMP_MASS: i32 = 1385;
/// Probes per pilot (probescanning.const.MAX_PROBES).
const MAX_PROBES: usize = 8;
/// A scan's certainty from covering probes: sum of (strength x falloff x ease) / this.
const CERTAINTY_DIVISOR: f64 = 80.0;
/// Server design: scan ease for both ends of a wormhole connection.
const WORMHOLE_SCAN_EASE: f64 = 0.8;
/// Server design: minimum cone direction length for stable normalization.
const CONE_DIRECTION_MIN_LENGTH: f64 = 1e-9;
/// Geometry: a cone's half-angle is its full angle divided by two.
const CONE_HALF_ANGLE_DIVISOR: f64 = 2.0;
/// Pilots jump through a wormhole within this distance of it (m).
const WORMHOLE_JUMP_RANGE: f64 = 5000.0;
/// After a jump, a pilot can't use the same connection again for this long (s).
const POLARIZATION_SECS: i64 = 300;
/// Existing server policy: recovered probes take this long to disappear.
const PROBE_RECOVERY_DELAY_MS: u64 = 2000;
/// Sites sit this far off a planet (m).
const SITE_OFFSET: (f64, f64) = (8_000_000.0, 30_000_000.0);


fn pick<T: Clone>(items: &[T]) -> Option<T> {
    (!items.is_empty()).then(|| items[(rand01() * items.len() as f64) as usize % items.len()].clone())
}

fn offset(p: V3, d: f64) -> V3 {
    let v = rand_dir();
    [p[0] + v[0] * d, p[1] + v[1] * d, p[2] + v[2] * d]
}

fn pos_value(p: V3) -> Value {
    Value::tuple(p.map(Value::Float))
}

/// A scan target ID like `ABC-123`, unique among `taken`.
fn target_id(taken: &HashSet<String>) -> String {
    loop {
        let letter = || (b'A' + (rand01() * 26.0) as u8 % 26) as char;
        let id = format!("{}{}{}-{:03}", letter(), letter(), letter(), (rand01() * 1000.0) as u32 % 1000);
        if !taken.contains(&id) {
            return id;
        }
    }
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Anomaly,
    Signature,
}

#[derive(Clone)]
struct Wormhole {
    type_id: i32,
    dest_system: i64,
    dest_class: i64,
    /// The site at the other end.
    other: i64,
    born: i64,
    life_minutes: f64,
    mass_max: f64,
    mass_used: f64,
    jump_mass: f64,
    /// The destination region's nebula graphic (slimItem.nebulaType).
    nebula: i64,
}

#[derive(Clone)]
struct Site {
    id: i64,
    target: String,
    system: i64,
    pos: V3,
    kind: Kind,
    strength_attr: i64,
    /// How readily probes resolve it: 1.0 easy, lower is harder.
    ease: f64,
    dungeon_id: Option<i64>,
    name_id: Option<i64>,
    archetype: Option<i64>,
    faction: Option<i64>,
    difficulty: i64,
    /// What the sensor overlay shows for a signature before it is scanned.
    overlay_pos: V3,
    deviation: f64,
    wormhole: Option<Wormhole>,
    /// NPCs spawned on first arrival, or an empty reservation while spawning;
    /// not kept over a restart.
    npcs: Option<Vec<i64>>,
    /// The wormhole is in space (it appears once someone warps to it).
    in_space: bool,
    /// Hackable containers or mining rocks, with an empty reservation while spawning.
    containers: Option<Vec<i64>>,
    hacked: Vec<i64>,
    content_version: Option<String>,
    run: dungeons::Run,
}

impl Site {
    fn is_hack_site(&self) -> bool {
        matches!(self.strength_attr, STRENGTH_RADAR | STRENGTH_MAGNETOMETRIC)
    }

    /// Ore and ice anomalies and gas signatures hold a field to mine (services/mining);
    /// its rocks are kept in `containers`.
    fn mining_field(&self) -> Option<crate::space::asteroids::Field> {
        match self.archetype {
            Some(ARCHETYPE_ORE) => Some(crate::space::asteroids::Field::Ore),
            Some(ARCHETYPE_ICE) => Some(crate::space::asteroids::Field::Ice),
            Some(ARCHETYPE_GAS) => Some(crate::space::asteroids::Field::Gas),
            _ => None,
        }
    }
}

struct Probe {
    char_id: i64,
    system: i64,
    type_id: i32,
    binding_owner: Option<i64>,
    pos: V3,
    expiry: i64,
    /// Launch-time module/hull percentages for the client's empty-launcher
    /// breakdown (display only; scans re-read the fit).
    bonuses: ProbeBonuses,
}

#[derive(Default)]
struct State {
    sites: HashMap<i64, Site>,
    /// Systems whose sites are in `sites`.
    loaded: HashSet<i64>,
    probes: HashMap<i64, Probe>,
    /// (character, site) scanned down to a warpable result.
    scanned: HashSet<(i64, i64)>,
    /// (character, system) -> result IDs last reported, for absentTargets.
    reported: HashMap<(i64, i64), HashSet<String>>,
    /// (character, connection) -> polarization end (FILETIME); a connection is keyed by
    /// the lower site ID of its two ends.
    polarized: HashMap<(i64, i64), i64>,
    /// Weak connection gates let completed connections release their mutex.
    wormhole_gates: HashMap<i64, std::sync::Weak<tokio::sync::Mutex<()>>>,
    /// Asteroid belts whose rats are in space or that were cleared recently (belt_rats).
    belts: HashSet<i64>,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    infinity_core::poison::lock_or_exit(STATE.get_or_init(Default::default).lock())
}

/// Scanner probes still owned by a pilot prevent a safe logoff.
pub(crate) fn has_active_probes(character: i64) -> bool {
    state().probes.values().any(|probe| probe.char_id == character && probe.expiry > filetime_now())
}

fn system_sites(system: i64) -> Vec<Site> {
    state().sites.values().filter(|s| s.system == system && !upgrades::retiring(s.id)
        && s.run.instance.as_ref().is_none_or(|i| i.entered_at.is_some() && i.terminal.is_none() && i.expires_at > filetime_now())).cloned().collect()
}

// ---------------------------------------------------------------- systems

struct SystemInfo {
    security: f64,
    faction: Option<i64>,
    region: i64,
    class: i64,
}



/// Sites and mission sites are placed clear of planets' surfaces; ones made before that
/// (measured from the centre, so inside large planets) are moved out at startup, with
/// their scan overlay positions and any asteroids.
pub async fn unbury_sites(db: &Db, sde: &Sde) -> Result<(), CallError> {
    for (table, exploration) in [(infinity_storage::dao::exploration::EXPLORATION_SITES_TABLE, true), (infinity_storage::dao::exploration::AGENT_MISSIONS_TABLE, false)] {
        let rows = infinity_storage::dao::exploration::repair_rows(db, exploration).await.map_err(db_err)?;
        for r in rows {
            let id = r.id;
            let old = r.old;
            let nearest = sde.map.celestials(r.system)
                .filter(|p| p.group_id == Some(i64::from(GROUP_PLANET)))
                .filter_map(|p| {
                    let planet = [p.x?, p.y?, p.z?];
                    let squared = (planet[0] - old[0]).powf(2.0)
                        + (planet[1] - old[1]).powf(2.0)
                        + (planet[2] - old[2]).powf(2.0);
                    Some((p.item_id, planet, p.radius.unwrap_or(0.0), squared))
                })
                .min_by(|a, b| a.3.total_cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
            let Some((_, planet, radius, squared)) = nearest else { continue };
            if !(squared.sqrt() < radius + SITE_REPAIR_CLEARANCE) { continue; }
            let new = off_surface(planet, radius, site_distance());
            let delta = [new[0] - old[0], new[1] - old[1], new[2] - old[2]];
            if exploration {
                let site: i64 = id.parse().unwrap_or(0);
                infinity_storage::dao::exploration::move_exploration(db, site, delta).await.map_err(db_err)?;
            } else {
                infinity_storage::dao::exploration::move_mission(db, &id, delta).await.map_err(db_err)?;
            }
            info!(target: "infinity_server::services::exploration", "exploration: moved {table} {id} out of a planet");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- generation

struct DungeonPick {
    id: i64,
    name_id: Option<i64>,
    difficulty: i64,
}




/// Has `char_id` scanned this signature down (this session or before)?
async fn is_scanned(db: &Db, char_id: i64, site_id: i64) -> Result<bool, CallError> {
    if state().scanned.contains(&(char_id, site_id)) {
        return Ok(true);
    }
    let found = infinity_storage::dao::exploration::is_scanned(db, char_id, site_id).await.map_err(db_err)?;
    if found {
        state().scanned.insert((char_id, site_id));
    }
    Ok(found)
}




/// dogmaIM.LaunchProbes(launcherID, count): probes leave the launcher's charge stack.
pub async fn launch_probes(c: &mut Client, call: &Call<'_>) -> CallResult {
    let module = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
    let wanted = call.args.get(1).and_then(|v| v.as_int()).unwrap_or(1).clamp(1, MAX_PROBES as i64);
    let (Some(system), Some(ship), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("shipid"), c.session.int("charid")) else {
        return Ok(Value::None);
    };
    let Some(flag) = infinity_storage::dao::exploration::module_flag(&c.db, module, ship).await.map_err(db_err)?
    else {
        return Ok(Value::None);
    };
    // Only a real scan-probe launcher and a real scanner charge may mint
    // scanner state: a forged call naming another charged module (for example
    // an interdiction sphere launcher) must not consume or create probes here.
    let launcher_ok = infinity_service::items::load_items(&c.db, c.world.sde(), infinity_storage::dao::items::loading::ItemQuery::Id(module)).await.map_err(db_err)?
        .first().and_then(|item| c.world.sde().types.get(item.type_id))
        .is_some_and(|data| data.group_id == Some(GROUP_SCAN_PROBE_LAUNCHER));
    if !launcher_ok { return Ok(Value::None); }

    let rows = super::combat::loaded::rows(&c.db, &c.world, Some(system), ship).await?;
    let Some((probe_type, have)) = rows.iter().find(|r| r.flag_id == flag).map(|r| (r.type_id, r.quantity))
    else {
        return Err(CallError::User { msg: messages::MSG_NO_CHARGES.into(), dict: vec![] });
    };
    let out = state().probes.values().filter(|p| p.char_id == char_id && p.system == system).count();
    if !c.world.sde().types.get(probe_type).is_some_and(|data| data.group_id == Some(infinity_core::consts::GROUP_SCANNER_PROBE)) {
        return Ok(Value::None);
    }

    let cap = (MAX_PROBES - out.min(MAX_PROBES)) as i64;
    if wanted.min(have).min(cap) <= 0 {
        return Ok(Value::None);
    }
    let now = filetime_now();
    let armed = super::combat::loaded::LoadedHolds::arm(&c.world, &[(system, ship)], notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let _market = infinity_economy::market::lock().await;
    let _ship_guard = c.world.lock_ship(ship).await;
    let mut holds = super::combat::loaded::LoadedHolds::lock(&c.world, armed, notify_error(messages::fitting::CHARGES_SETTLING)).await?;
    let settle = holds.settlement();
    let (pos, token, bonuses) = c.world.with(system, move |s| {
        (
            s.sample_position(ship).unwrap_or([0.0; 3]),
            s.fitted_charge_token(ship, module),
            s.with_combat_fit(ship, |fit, _, _| probe_bonuses(&fit.dogma, module, probe_type)).unwrap_or_default(),
        )
    }).await.unwrap_or(([0.0; 3], None, ProbeBonuses::default()));
    enum Launch { Probes }
    crate::progress::leaf_effect!(Launch);
    let user_id = c.login.user_id;
    let db = c.db.clone();
    holds.may_execute();
    let result = db.transaction(
        move |tx, outbox: &mut Outbox<Launch>| {
            let settle = settle.clone();
            Box::pin(async move {
                settle.settle_in(tx, outbox).await?;
                let Some(row) = infinity_storage::dao::items::charges::loaded(tx, ship, flag).await.map_err(db_err)?
                else {
                    return Err(infinity_service::call::notify_error(messages::INSUFFICIENT_PROBE_LAUNCHER_PROBES));
                };
                let (type_id, have, take) = (row.type_id, row.quantity, wanted.min(row.quantity).min(cap));
                if row.binding_owner.is_some_and(|owner| owner != char_id) {
                    return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
                }
                if take <= 0 { return Ok((false, type_id, take, Vec::new(), row.binding_owner)); }
                let remaining = infinity_storage::dao::exploration::consume_probes(tx, ship, flag, type_id, have, take).await.map_err(db_err)?
                    .ok_or_else(|| infinity_service::call::notify_error(messages::INSUFFICIENT_PROBE_LAUNCHER_PROBES))?;
                outbox.notify_client("OnModuleAttributeChanges", vec![super::combat::quantity_change(char_id, ship, flag, type_id, remaining, remaining + take)]);
                outbox.operation(Launch::Probes);
                let seeds = super::combat::loaded::seed_entries(tx, ship, &[(module, flag)]).await?;
                Ok::<_, CallError>((remaining == 0, type_id, take, seeds, row.binding_owner))
            })
        },
        |(depleted, type_id, take, seeds, binding_owner), outbox: Outbox<Launch>| {
            let c = &mut *c;
            async move {
            let world = c.world.clone();
            if let Some(token) = token.filter(|token| depleted && token.type_id == type_id) {
                world.post(system, move |s| {
                    s.remove_fitted_charge(token);
                });
            }
            for effect in outbox.into_entries() {
                match effect {
                    Effect::Notification(notification) => notification.dispatch(&world, Some(&mut *c))?,
                    Effect::Operation(Launch::Probes) => {
                        world.abort_safe_logoff(char_id, crate::space::safe_logoff::Reason::Launch);
                        let lifetime_ms = world.sde().types.attribute(type_id, ATTR_EXPLOSION_DELAY).unwrap_or(3_600_000.0);
                        let expiry = now + (lifetime_ms * 10_000.0) as i64;
                        for _ in 0..take {
                            let id = crate::space::probe_ids::next_probe_id();
                            let probe = Probe { char_id, system, type_id, binding_owner, pos, expiry, bonuses };
                            c.notify("OnNewProbe", vec![probe_value(id, &probe)]);
                            state().probes.insert(id, probe);
                        }
                    },
                }
            }
            Ok((type_id, take, seeds))
            }
        },
    ).await;
    let seeds = match &result { Ok((_, _, seeds)) => vec![(ship, seeds.clone())], _ => Vec::new() };
    let (type_id, take, _) = holds.finish(&db, &c.world, result, &seeds).await?;
    info!(target: "infinity_server::services::exploration", user = user_id, "launched {take} probes of {type_id} from {module}");
    Ok(Value::None)
}

/// A pilot arrived at `belt`: unless disabled, its rats are still about, or it
/// was cleared within the configured respawn delay, the region's pirates spawn.
/// Other celestials and wormhole space get none.
pub async fn belt_rats(db: &Db, world: &Arc<World>, user_id: i64, system: i64, belt: i64, center: V3) -> Result<(), CallError> {
    if !infinity_config::game().npc.belt_rats || state().belts.contains(&belt) {
        return Ok(());
    }
    let is_belt = world.sde().map.celestial(belt).is_some_and(|body| body.group_id == Some(i64::from(GROUP_ASTEROID_BELT)));
    let info = system_info(world.sde(), system)?;
    if !is_belt || (1..=6).contains(&info.class) || !state().belts.insert(belt) {
        return Ok(());
    }
    let faction = pirate_faction(info.faction, info.region);
    let groups: Vec<String> = belt_classes(info.security).iter().map(|class| format!("{} {class}", rat_prefix(faction))).collect();
    let [min, max] = infinity_config::game().npc.belt_spawn_range_m;
    let spawned = match spawn_rats(db, world, system, center, faction, &groups, (min as f64, max as f64)).await {
        Ok(s) => s,
        Err(e) => {
            state().belts.remove(&belt);
            return Err(e);
        }
    };
    info!(target: "infinity_server::services::exploration", user = user_id, "belt {belt} in {system}: spawned {} rats", spawned.len());
    world.post(system, move |s| {
        let group = s.spawn_group(spawned, move |s| {
            s.schedule(seconds_to_ms(infinity_config::game().npc.belt_rat_respawn_secs as f64), move |_| {
                state().belts.remove(&belt);
            });
        });
        // A live, non-empty group gets its belt origin for the idle-unload
        // sleep admission in this same actor turn; a refused mark only keeps
        // the strict blocker and rolls nothing back.
        if s.group_remaining(group) != 0
            && !s.mark_npc_group_sleepable(group, crate::space::system::npc_sleep::NpcSpawnOrigin::Belt(belt)) {
            warn!(target: "infinity_server::services::exploration", system, belt, group, "belt NPC group refused sleep marking");
        }
    });
    Ok(())
}

pub(super) fn err_text(e: CallError) -> String {
    match e {
        CallError::Internal(e) => format!("{e:#}"),
        CallError::User { msg, .. } => msg,
    }
}


/// beyonce.CmdWarpToStuff('scan', targetID): warp to an anomaly or a scanned-down signature.
/// Where a scan result is, if the pilot may bookmark it: anomalies, and signatures they
/// scanned down to 100%.
pub(super) async fn scan_result_position(db: &Db, system: i64, char_id: i64, target: &str) -> Result<Option<[f64; 3]>, CallError> {
    let Some(site) = system_sites(system).into_iter().find(|s| s.target == target) else { return Ok(None) };
    if site.kind == Kind::Signature && !is_scanned(db, char_id, site.id).await? {
        return Ok(None);
    }
    Ok(Some(site.pos))
}

pub(super) async fn warp_to_scan(c: &mut Client, target: &str, min_range: f64, order: Option<super::fleets::warp::Order>) -> CallResult {
    let (Some(system), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("charid")) else { return Ok(Value::None) };
    let site = system_sites(system).into_iter().find(|s| s.target == target);
    let Some(site) = site else { return Err(notify_error(messages::SCAN_RESULT_GONE)) };
    if site.kind == Kind::Signature && !is_scanned(&c.db, char_id, site.id).await? {
        return Err(notify_error(messages::SIGNATURE_REQUIRES_FULL_SCAN_FOR_WARP));
    }
    if site.wormhole.is_some() {
        ensure_wormhole_ball(&c.db, &c.world, site.id).await?;
        return super::ship::warp_destination(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), order, crate::space::system::warp::WarpDestination::Ordinary { point: site.pos, object_radius: Some(3000.0), min_range }, None, Value::Dict(vec![])).await;
    }
    let on_exit = landing::callback(&c.db, &c.world, c.login.user_id, char_id, site.id, None)?;
    let point = if site.run.instance.is_some() {
        let definition = dungeons::definition(&site)?;
        let arrival = definition.room(definition.entry).ok_or_else(|| CallError::Internal(anyhow::anyhow!("activity entry room missing")))?.arrival;
        std::array::from_fn(|axis| site.pos[axis] + arrival[axis])
    } else { site.pos };
    super::ship::warp_destination(&infinity_service::identity::Identity::from_session(&c.session), &c.db, &c.world, c.session.int("solarsystemid"), order, crate::space::system::warp::WarpDestination::Site { point, min_range, site_id: site.id }, Some(on_exit), Value::Dict(vec![])).await
}



/// What a hackable container is, for the analyzer and the minigame.
pub(super) struct HackTarget {
    pub tier: i64,
    pub relic: bool,
    pub hacked: bool,
}

pub(super) fn hack_target(container: i64) -> Option<HackTarget> {
    state().sites.values().find(|s| s.containers.as_ref().is_some_and(|c| c.contains(&container))).map(|s| HackTarget {
        tier: s.difficulty,
        relic: s.strength_attr == STRENGTH_MAGNETOMETRIC,
        hacked: s.hacked.contains(&container),
    })
}

/// An unhacked site container can't be opened.
pub(super) fn container_locked(container: i64) -> bool {
    hack_target(container).is_some_and(|t| !t.hacked)
}

/// Preserve authored names and object metadata when changing hack state.
fn set_container_security(ball:&mut Ball,security_state:i64) {
    if let Some((_,value))=ball.slim.iter_mut().find(|(key,_)|*key=="hackingSecurityState") {
        *value=Value::Int(security_state);
    } else {
        ball.slim.push(("hackingSecurityState",Value::Int(security_state)));
    }
}

/// Show a container as secure (0), being hacked (1) or hacked (2).
pub(super) async fn set_container_state(world: &World, system: i64, container: i64, security_state: i64) {
    let Some(mut ball) = world.remove_ball(system, container).await else { return };
    set_container_security(&mut ball,security_state);
    let _ = world.add_ship(system, ball).await;
}
/// Locked variant for callers that retain the market guard through publication.
async fn set_container_state_locked(
    world: &World,
    system: i64,
    container: i64,
    security_state: i64,
    market: &infinity_economy::market::economy_lock::Guard,
) -> Result<(), CallError> {
    let Some(mut ball) = world.remove_ball(system, container).await else { return Ok(()) };
    set_container_security(&mut ball,security_state);
    world.add_ship_locked(system, ball, market).await.map_err(CallError::Internal)
}

/// A won hack: the container opens to its hacker, and once every container of the site
/// is open the site winds down.
pub(super) async fn container_hacked(db: &Db, world: &Arc<World>, container: i64, char_id: i64, context: FactContext) -> Result<(), CallError> {
    let Some((site_id, system)) = state().sites.values()
        .find(|s| s.containers.as_ref().is_some_and(|c| c.contains(&container))).map(|s| (s.id, s.system)) else {
        return Ok(());
    };
    let admission = world.admission(system).map_err(db_err)?;
    let _trading = infinity_economy::market::lock().await;
    admission.check().map_err(db_err)?;
    enum Completion { Open(Site) }
    crate::progress::leaf_effect!(Completion);
    db.transaction(
        move |tx, outbox: &mut Outbox<Completion>| {
            let mut context = context.clone();
            Box::pin(async move {
                let Some(site) = infinity_storage::dao::exploration::claim_hacked_container(tx, site_id, container).await.map_err(db_err)? else {
                    return Ok(());
                };
                let kind = match site.strength_attr {
                    STRENGTH_RADAR => HackKind::Data,
                    STRENGTH_MAGNETOMETRIC => HackKind::Relic,
                    _ => return Err(CallError::Internal(anyhow::anyhow!("hack site has unknown classification"))),
                };
                let target = infinity_storage::dao::items::loading::load_items(tx, infinity_storage::dao::items::loading::ItemQuery::Id(container)).await.map_err(db_err)?
                    .into_iter().next().ok_or_else(|| CallError::Internal(anyhow::anyhow!("hack target missing")))?;
                let org = infinity_storage::dao::characters::members::organization(tx, char_id).await.map_err(db_err)?;
                context.corporation_id = org.as_ref().map(|o| o.corporation_id);
                context.alliance_id = org.and_then(|o| o.alliance_id);
                context.system_id = Some(site.system);
                if let Some(ship) = context.ship_id {
                    context.ship_type_id = infinity_storage::dao::items::loading::load_items(tx, infinity_storage::dao::items::loading::ItemQuery::Id(ship)).await.map_err(db_err)?.first().map(|item| item.type_id);
                }
                outbox.event(crate::lua::events::GameEvent::ContainerHacked {
                    char_id, container_id: container, container_type: target.type_id, site_id,
                    archetype: site.archetype, hack_kind: kind, occurred_at: filetime_now(), context,
                });
                infinity_storage::dao::exploration::set_container_owner(tx, container, char_id).await.map_err(db_err)?;
                infinity_storage::dao::exploration::add_successful_participants(tx, site_id, &[char_id]).await.map_err(db_err)?;
                let site = site_from_row(site);
                let site_kind = match kind {
                    HackKind::Data => infinity_service::facts::SiteKind::Data,
                    HackKind::Relic => infinity_service::facts::SiteKind::Relic,
                };
                // The retained content rule and durable original membership
                // prove All/Any/ObjectKeys in this successful hack transaction.
                dungeons::complete_in(tx, outbox, &site, site_kind, filetime_now()).await?;
                outbox.operation(Completion::Open(site));
                Ok(())
            })
        },
        |(), outbox: Outbox<Completion>| async move {
            let mut opened = None;
            for effect in outbox.into_entries() {
                match effect {
                    Effect::Notification(notification) => notification.dispatch(world, None)?,
                    Effect::Operation(Completion::Open(site)) => {
                        let site_id = site.id;
                        if let Some(current) = state().sites.get_mut(&site_id) { current.hacked = site.hacked; }
                        set_container_state_locked(world, site.system, container, 2, &_trading).await?;
                        opened = Some(site_id);
                    }
                }
            }
            drop(_trading);
            if let Some(site) = opened { dungeons::hacked(db, world, site).await?; }
            Ok(())
        },
    ).await
}

// ---------------------------------------------------------------- GM commands (services/slash)

fn gm_error(text: &str) -> CallError {
    CallError::User { msg: messages::MSG_SLASH_ERROR.into(), dict: vec![("reason".into(), Value::unicode(text))] }
}

/// /wh: a wormhole (in this system if there is one), scanned down and in space, with the
/// GM teleported next to it.
pub(super) async fn gm_wormhole(c: &mut Client) -> Result<String, CallError> {
    let (Some(system), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("charid")) else { return Err(gm_error(messages::GM_UNDOCK_FIRST)) };
    ensure_loaded(&c.db, &c.world, system).await?;
    ensure_static_exit(&c.db, &c.world, system).await?;
    let mut here: Vec<Site> = system_sites(system).into_iter().filter(|s| s.wormhole.is_some() && polarization(char_id, s.id).is_none()).collect();
    here.sort_by_key(|s| !s.wormhole.as_ref().is_some_and(|w| (7..=9).contains(&w.dest_class)));
    let site = match here.into_iter().next() {
        Some(s) => s,
        None => {
            let r = infinity_storage::dao::exploration::random_wormhole(&c.db).await.map_err(db_err)?
                .ok_or_else(|| gm_error(messages::GM_NO_WORMHOLES))?;
            let (id, other_system) = (r.site_id, r.system_id);
            ensure_loaded(&c.db, &c.world, other_system).await?;
            state().sites.get(&id).cloned().ok_or_else(|| gm_error(messages::GM_WORMHOLE_CLOSED))?
        }
    };
    let w = site.wormhole.clone().ok_or_else(|| gm_error(messages::GM_NOT_WORMHOLE))?;
    complete_scans(&c.db, char_id, &[ResolvedSignature::from(&site)], &fact_context(c, FactOrigin::Gm)).await?;
    ensure_wormhole_ball(&c.db, &c.world, site.id).await?;
    super::ship::transport::relocate(c, super::ship::transport::Destination::Space {
        system: site.system, position: [site.pos[0] + 6000.0, site.pos[1], site.pos[2]],
    }).await?;
    Ok(messages::gm_wormhole_result(&site.target, w.type_id, site.system, w.dest_system, w.dest_class))
}

/// /scanall: every signature in the system scanned down for the GM.
pub(super) async fn gm_scan_all(c: &mut Client) -> Result<String, CallError> {
    let (Some(system), Some(char_id)) = (c.session.int("solarsystemid"), c.session.int("charid")) else { return Err(gm_error(messages::GM_UNDOCK_FIRST)) };
    ensure_loaded(&c.db, &c.world, system).await?;
    let sites = system_sites(system);
    let signatures: Vec<ResolvedSignature> = sites.iter().filter(|s| s.kind == Kind::Signature).map(ResolvedSignature::from).collect();
    complete_scans(&c.db, char_id, &signatures, &fact_context(c, FactOrigin::Gm)).await?;
    let results: Vec<Value> = sites.iter().map(|s| result_value(s, 1.0, 0.0)).collect();
    state().reported.insert((char_id, system), sites.iter().map(|s| s.target.clone()).collect());
    c.notify("OnSystemScanStopped", vec![Value::list([]), Value::List(results), Value::list([])]);
    Ok(messages::gm_sites_scanned(sites.len()))
}

/// The content class a /sites row reports, most specific first: wormhole, mined
/// field, then the signature's strength attribute. Static labels are borrowed;
/// only the wormhole's dynamic detail allocates.
fn gm_site_class(s: &Site) -> Cow<'static, str> {
    if let Some(w) = &s.wormhole {
        return Cow::Owned(messages::gm::gm_wormhole_site(w.type_id, w.dest_system, w.dest_class));
    }
    use crate::space::asteroids::Field;
    Cow::Borrowed(match s.mining_field() {
        Some(Field::Ore) => messages::gm::GM_SITE_ORE,
        Some(Field::Ice) => messages::gm::GM_SITE_ICE,
        Some(Field::Gas) => messages::gm::GM_SITE_GAS,
        None => match s.strength_attr {
            STRENGTH_RADAR => messages::gm::GM_SITE_DATA,
            STRENGTH_MAGNETOMETRIC => messages::gm::GM_SITE_RELIC,
            STRENGTH_LADAR => messages::gm::GM_SITE_GAS,
            STRENGTH_GRAVIMETRIC => messages::gm::GM_SITE_MINING,
            STRENGTH_ALL => messages::gm::GM_SITE_COMBAT,
            _ => messages::gm::GM_SITE_UNKNOWN,
        },
    })
}

/// /sites (alias /sigs): what this system holds, by real site ID.
pub(super) async fn gm_sites(c: &mut Client) -> Result<String, CallError> {
    let Some(system) = c.session.int("solarsystemid") else { return Err(gm_error(messages::GM_UNDOCK_FIRST)) };
    ensure_loaded(&c.db, &c.world, system).await?;
    let mut lines = vec![];
    for s in system_sites(system) {
        let name = s.name_id.and_then(|id| c.world.sde().localization.chinese(id)).unwrap_or_default();
        let what = gm_site_class(&s);
        let kind = if s.kind == Kind::Anomaly { messages::gm::GM_SITE_ANOMALY } else { messages::gm::GM_SITE_SIGNATURE };
        let strength = (s.kind == Kind::Signature).then_some(s.ease * PERCENT_SCALE);
        lines.push(messages::gm::gm_site_row_strength(s.id, &s.target, kind, &what, name, strength));
    }
    lines.sort();
    Ok(lines.join("\n"))
}

/// /overlayrefresh: resend the caller's already-loaded tracker; the mechanism
/// lives in scanning.rs with the other overlay code.
pub(super) fn gm_overlay_refresh(c: &mut Client) -> Result<String, CallError> {
    scanning::refresh_overlay(c)
}

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "dungeon" => dungeon::dispatch(c, call),
        "scanMgr" => scan_mgr::dispatch(c, call).await,
        "wormholeMgr" => wormhole_mgr::dispatch(c, call).await,
        "keeper" => dungeons::gates::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-content"))] pub(super) mod tests;
#[cfg(all(test, feature = "tests-social"))]
#[path = "tests/project_fixture.rs"]
pub(in crate::services) mod project_fixture;
