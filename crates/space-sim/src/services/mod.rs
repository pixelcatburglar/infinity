//! Remote service routing, location-binding validation, randomness and site placement.
//! Dependency-neutral inputs and projections live in infinity-service; closed social and
//! growth business lives in infinity-social. Individual modules document their client
//! contracts; scanning consumers include `eve/client/script/parklife/scanSvc.py:193-198`.
//! Placement is server design, not a client-provided position generator: it uses
//! celestials from the shared SDE, while each service retains its own fallback and
//! offset policy. Runtime corporation data comes from the game database. Unsupported
//! services fall through the dispatch chain; feature limitations are documented in
//! their modules.
//! Scheduler registration supplies the durable periodic maintenance scans persisted in
//! game.jobs; there are no detached maintenance sleeps. Successful periodic completion
//! atomically reschedules the job. Boot seeds only absent or dead jobs, preserving existing
//! deadlines and leases. Local active IDs are excluded from reclaim to prevent overlapping
//! scans in one process; leases are not renewed.

mod account;
pub mod abyssal;
pub mod achievements;
mod agency;
pub mod alert;
mod alliances;
mod amplification_matrix;
mod authentication;
mod bannedwords;
mod bills;
mod bookmarks;
pub mod bounty;
mod brawl;
mod cache;
pub(crate) mod character;
pub(crate) mod character_titles;
pub(crate) mod chat;
pub mod clones;
pub(crate) mod combat;
mod charsel;
mod config;
mod contracts;
pub mod corps;
pub(crate) mod crimewatch;
mod crates;
pub mod daily_goals;
pub(crate) mod dogma;
pub(crate) mod drones;
mod dynamic_items;
pub(crate) mod effects;
pub(crate) mod exploration;
mod expert_systems;
mod event_log;
pub(crate) mod fit;
pub(crate) mod fighters;
mod space_balls;
mod fixed;
mod fw_victory_point_mgr;
pub(crate) mod fleets;
mod fitting;
pub(crate) mod hacking;
pub mod industry;
mod insurance;
pub(crate) mod inventory;
pub(crate) mod password;
pub mod ship_cosmetics_mgr;
mod item_launch;
pub(crate) mod items;
pub mod legacy_achievements;
pub(crate) mod mail;
pub(crate) mod market;
pub(crate) mod map;
mod npe;
mod offices;
pub(crate) mod online_status;
pub(crate) mod mining;
pub(crate) mod missions;
mod planet_mgr;
pub(crate) mod presence;
pub mod projects;
mod repair;
mod search;
pub(crate) mod repairable_ship;
pub mod ship;
pub mod sovereignty;
pub mod skyhooks;
pub mod mercenary_dens;
pub mod workforce;
pub mod sov_upgrades;
#[cfg(all(test, feature = "tests-services"))]
mod settings_sharing;
pub mod skill_plans;
pub mod skills;
pub mod standings;
mod slash;
mod station;
pub(crate) mod soul_bound;
pub mod subscriptions;
mod store;
mod structure_directory;
mod super_weapon;
pub mod trade;
mod universe;
pub(crate) mod wars;
mod world_tasks;
pub(crate) mod ship_adaption;
pub(crate) mod ship_stance;
mod ship_stance_mgr;

pub use combat::recover_pending_reloads;
pub use exploration::unbury_sites;

pub fn scheduler_registrations() -> Vec<crate::scheduler::Registration> {
    let game = infinity_config::game();
    use crate::scheduler::{periodic, MARKET, CONTRACTS, BILLS, MINING_LEDGER, MINING_PROGRESS, MAP_HISTORY};
    vec![
        periodic(MARKET, market::lifecycle::expire_orders, game.market.maintenance_secs as u64),
        periodic(CONTRACTS, contracts::settle_auctions, game.contracts.maintenance_secs as u64),
        periodic(BILLS, bills::maintenance::run_billing, game.corporations.bills_maintenance_secs as u64),
        periodic(MINING_LEDGER, mining::retention::handle, game.mining.ledger_maintenance_secs as u64),
        periodic(MINING_PROGRESS, mining::progress::handle, game.mining.progress_aggregation_secs as u64),
        periodic(MAP_HISTORY, map::retention::handle, game.map.maintenance_secs as u64),
        trade::timeout_registration(),
        crate::scheduler::register(infinity_economy::bounty::rights::EXPIRY_KIND, bounty::kill_rights::expire),
        crate::scheduler::register(bounty::payout::KIND, bounty::payout::handle),
        crate::scheduler::register(bounty::npc::KIND, bounty::npc::handle),
        crate::scheduler::register(infinity_social::skills::completion::KIND, skills::completion::handle),
        crate::scheduler::register(infinity_social::skill_plans::recovery::KIND, skill_plans::recovery::handle),
        crate::scheduler::register(industry::completion::KIND, industry::completion::handle),
        crate::scheduler::register(chat::expiry::KIND, chat::expiry::handle),
        crate::scheduler::register(wars::deadlines::KIND, wars::deadlines::handle),
        crate::scheduler::register(infinity_social::corps::pending_kicks::KIND, corps::pending_kicks::handle),
        crate::scheduler::register(infinity_social::corps::sanctions::KIND, corps::sanctions::handle),
        crate::scheduler::register(infinity_social::corps::vote_close::KIND, corps::vote_close::handle),
        crate::scheduler::register(infinity_social::subscriptions::deadlines::KIND, subscriptions::deadlines::handle),
        crate::scheduler::register(ship_cosmetics_mgr::expiry::KIND, ship_cosmetics_mgr::expiry::handle),
        crate::scheduler::register(infinity_social::skills::alpha_injections::KIND, skills::alpha_injections::handle),
        crate::scheduler::register(repairable_ship::deadlines::PAYMENT, repairable_ship::deadlines::handle),
        crate::scheduler::register(repairable_ship::deadlines::DELIVERY, repairable_ship::deadlines::handle),
        crate::scheduler::register(repairable_ship::deadlines::WITHDRAW, repairable_ship::deadlines::handle),
        crate::scheduler::register(inventory::persistent_debris::KIND, inventory::persistent_debris::handle),
        crate::scheduler::register(ship::deployables::jobs::KIND, ship::deployables::jobs::handle),
        crate::scheduler::register(ship::deployables::jobs::LIFECYCLE_KIND, ship::deployables::jobs::handle_lifecycle),
        crate::scheduler::register(fighters::lifecycle::KIND, fighters::lifecycle::handle),
        crate::scheduler::register(projects::terminal::EXPIRY_KIND, projects::terminal::handle_expiry),
        crate::scheduler::register(projects::terminal::FINALIZE, projects::terminal::handle_finalize),
        crate::scheduler::register(projects::freelance::delivery_job::KIND, projects::freelance::delivery_job::run),
        sovereignty::jobs::policy_registration(),
        sovereignty::windows::registration(),
        sovereignty::windows::boundary::registration(),
        skyhooks::deadlines::registration(),
        mercenary_dens::deadlines::registration(),
        mercenary_dens::activities::registration(),
        sov_upgrades::deadlines::registration(),
        exploration::upgrades::registration(),
    ]
}

use crate::client::{short, Client};
use infinity_core::consts::{GROUP_PLANET, GROUP_SOLAR_SYSTEM, GROUP_STATION};
use marshal::Value;
use infinity_service::call::{Call, CallError, CallResult};
use infinity_sde::Sde;
use infinity_core::vector::V3;
use tracing::warn;

/// IEEE 754 binary64 has 53 significant bits; use the high bits of the random word.
const RANDOM_SIGNIFICANT_BITS: u32 = f64::MANTISSA_DIGITS;
/// Diameter of the unit sphere, mapping a unit random value to [-1, 1).
const UNIT_SPHERE_DIAMETER: f64 = 2.0;
/// Design policy: flatten random site directions toward the system plane.
const SITE_DIRECTION_FLATTENING: f64 = 0.2;
/// Design policy: guard normalization of a near-zero site direction.
const SITE_DIRECTION_EPSILON: f64 = 1e-9;

/// The pilot's ship was destroyed: eject (raised by combat through the pilot's notify channel).
pub async fn ship_destroyed(c: &mut Client, args: &[Value]) -> anyhow::Result<()> {
    let n = |i: usize| args.get(i).and_then(|v| v.as_float()).unwrap_or(0.0);
    let ship = args.first().and_then(|v| v.as_int()).unwrap_or(0);
    let Some(replacement_ship) = args.get(4).and_then(Value::as_int) else { return Ok(()) };
    let home = args.get(5).and_then(Value::as_int).zip(args.get(6).and_then(Value::as_int)).zip(args.get(7).and_then(Value::as_int)).zip(args.get(8).and_then(Value::as_int)).map(|(((a, b), c), d)| (a, b, c, d));
    let fleet_respawn = matches!(args.get(5), Some(Value::Bool(true))) && c.session.int("shipid") == Some(ship)
        && c.session.int("charid").is_some() && c.session.int("solarsystemid").is_some();
    ship::lose_ship(c, ship, replacement_ship, home, [n(1), n(2), n(3)]).await.map_err(|error| match error {
        CallError::Internal(error) => error,
        CallError::User { msg, .. } => anyhow::anyhow!(msg),
    })?;
    if fleet_respawn && c.session.int("shipid") == Some(replacement_ship) { c.notify("OnPlayerPodRespawn", vec![]); }
    Ok(())
}


/// Validate the location moniker against the caller's current session.
fn current_location_binding(c: &Client, call: &Call<'_>) -> Option<(Option<i64>, i64)> {
    let station = c.session.int("stationid");
    let system = if station.is_some() { c.session.int("solarsystemid2") } else { c.session.int("solarsystemid") }.filter(|id| *id > 0)?;
    let location = station.unwrap_or(system);
    let group = if station.is_some() { GROUP_STATION } else { GROUP_SOLAR_SYSTEM };
    if !call.bound || !matches!(call.bind_params, Some(Value::Tuple(parts)) if parts.len() == 2 && parts[0].as_int() == Some(location) && parts[1].as_int() == Some(group)) { return None; }
    Some((station, system))
}

fn unit_from_bits(bits: u64) -> f64 {
    (bits >> (u64::BITS - RANDOM_SIGNIFICANT_BITS)) as f64 / (1u64 << RANDOM_SIGNIFICANT_BITS) as f64
}

/// A uniformly distributed binary64 value in [0, 1).
pub fn rand01() -> f64 {
    unit_from_bits(crate::handshake::random_u64())
}

/// A random unit vector, uniform on the sphere.
pub fn rand_dir() -> V3 {
    let (z, a) = (rand01() * UNIT_SPHERE_DIAMETER - 1.0, rand01() * std::f64::consts::TAU);
    let r = (1.0 - z * z).sqrt();
    [r * a.cos(), z, r * a.sin()]
}



/// Choose a planet and its radius; callers retain their fallback and offset policy.
pub fn site_position(sde: &Sde, system: i64) -> Option<(V3, f64)> {
    let planets = || sde.map.celestials(system).filter(|p| p.group_id == Some(i64::from(GROUP_PLANET)));
    let count = planets().count();
    if count == 0 { return None; }
    let p = planets().nth((rand01() * count as f64) as usize)?;
    Some(([p.x.expect("planet x"), p.y.expect("planet y"), p.z.expect("planet z")], p.radius.unwrap_or(0.0)))
}

/// A point `distance` above a body's surface, in a random direction near the system plane.
pub(super) fn off_surface(center: V3, radius: f64, distance: f64) -> V3 {
    let v = rand_dir();
    let flat = [v[0], v[1] * SITE_DIRECTION_FLATTENING, v[2]];
    let len = crate::space::dist(flat, [0.0; 3]).max(SITE_DIRECTION_EPSILON);
    let d = radius + distance;
    [center[0] + flat[0] / len * d, center[1] + flat[1] / len * d, center[2] + flat[2] / len * d]
}


/// `MachoBindObject(bindParams, call)` -> `(boundObject, result of call or None)`.
async fn bind_object(c: &mut Client, call: &Call<'_>) -> CallResult {
    let params = call.args.first().cloned().unwrap_or(Value::None);
    let object = c.bind(call.service, params.clone());
    let mut ret = Value::None;
    if let Some([method, args, kwargs]) = call.args.get(1).and_then(|v| v.items()) {
        let method = method.as_text().map(|m| m.into_owned()).unwrap_or_default();
        let args = args.items().map(|a| a.to_vec()).unwrap_or_default();
        let inner = Call { request: call.request, service: call.service, method: &method, args: &args, kwargs, bound: true, bind_params: Some(&params) };
        ret = Box::pin(dispatch(c, &inner)).await?;
    }
    // Binding the remote ballpark is the client's signal that it is ready for destiny state.
    if call.service == "beyonce" {
        ship::send_state(c).await?;
        if let (Some(char_id), Some(system_id)) = (c.session.int("charid"), c.session.int("solarsystemid")) {
            let world = c.world.clone();
            if let Err(error) = c.db.transaction(
                |_, outbox: &mut crate::db::outbox::Outbox| Box::pin(async move {
                    outbox.event(crate::lua::events::GameEvent::BallparkBound { char_id, system_id });
                    Ok::<_, CallError>(())
                }),
                |value, outbox| async move { crate::db::outbox::dispatch_world(value, outbox, &world) },
            ).await {
                tracing::warn!(target: "infinity_server::services", ?error, char_id, system_id, "ballpark bind event dispatch failed");
            }
        }
    }
    Ok(Value::tuple([object, ret]))
}

pub(crate) fn lua_fixed_claimed(call: &Call<'_>) -> bool { fixed::root(call).is_some() }

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> CallResult {
    // What the retail server answered for this build, where the client cached it.
    if !crate::lua::sovereignty_claimed(call) && !sov_upgrades::claimed(call)
        && !(call.service == inventory::INVENTORY && call.method == "ImportExportWithPlanet") {
        if let Some(v) = infinity_content::retail::cached_call(call.service, call.method, call.args) {
            return Ok(v);
        }
    }
    if call.method != "MachoResolveObject" && call.method != "MachoBindObject" {
        if crate::lua::enabled() {
            if let Some(reply) = crate::lua::dispatch(c, call).await { return reply; }
        } else if skyhooks::rpc::read_only(call) {
            return skyhooks::dispatch(c, call).await;
        }
        if crate::lua::sovereignty_claimed(call) || sov_upgrades::claimed(call) {
            return Err(CallError::Internal(anyhow::anyhow!("sovereignty content unavailable")));
        }
        if let Some(reply) = super_weapon::dispatch(c, call).await { return reply; }
        if let Some(reply) = cache::dispatch(c, call) { return reply; }
        if let Some(reply) = authentication::dispatch(c, call) { return reply; }
        if let Some(reply) = fixed::root(call) { return reply; }
        if let Some(reply) = chat::root(c, call).await { return reply; }
        if let Some(reply) = station::root(c, call).await { return reply; }
    }
    match (call.service, call.method) {
        // Monikers: every bindable service lives on this node.
        (_, "MachoResolveObject") => Ok(Value::Int(c.cfg.server.node_id)),
        (_, "MachoBindObject") => bind_object(c, call).await,


        ("trademgr", _) => trade::route(c, call).await,
        (inventory::INVENTORY, _) => inventory::dispatch(c, call).await.expect("inventory route"),

        ("config", _) => config::dispatch(c, call).await,


        ("charUnboundMgr", _) => charsel::dispatch(c, call).await,
        ("userSvc", "UserLogOffCharacter") => charsel::log_off(c).await,
        ("dogmaIM", _) => dogma::dispatch(c, call).await,

        _ => {
            if let Some(r) = legacy_achievements::dispatch(c, call).await { return r; }
            if let Some(r) = search::dispatch(c, call).await { return r; }
            if let Some(r) = world_tasks::dispatch(c, call) { return r; }
            if let Some(r) = repairable_ship::dispatch(c, call).await { return r; }
            if let Some(r) = ship_adaption::dispatch(c, call).await { return r; }
            if let Some(r) = amplification_matrix::dispatch(c, call) { return r; }
            if let Some(r) = brawl::dispatch(c, call) { return r; }
            if let Some(r) = bannedwords::dispatch(call) { return r; }
            if let Some(r) = planet_mgr::dispatch(c, call) { return r; }
            if let Some(r) = ship_cosmetics_mgr::dispatch(c, call).await { return r; }
            if let Some(r) = ship_stance_mgr::dispatch(c, call).await { return r; }
            if let Some(r) = crates::dispatch(c, call).await { return r; }
            if let Some(r) = soul_bound::dispatch(c, call).await { return r; }
            if let Some(r) = alert::dispatch(c, call).await { return r; }
            if let Some(r) = event_log::dispatch(c, call).await { return r; }
            if let Some(r) = infinity_social::settings_sharing::dispatch(&c.db, c.login.user_id, call).await { return r; }
            if call.service == "invbroker" {
                if let Some(r) = inventory::dispatch(c, call).await {
                    return r;
                }
            }
            if let Some(r) = dynamic_items::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = crimewatch::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = bounty::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = infinity_social::calendar::dispatch(&infinity_social::mail::runtime::Context { db: &c.db, sde: &c.sde, session: &c.session, runtime: c.world.as_ref(), user_id: c.login.user_id }, call).await {
                return r;
            }
            if let Some(r) = bookmarks::dispatch(c, call).await {
                return r;
            }
            if call.service == "ownerGroupManager" {
                if let Some(r) = infinity_social::access_groups::dispatch(&c.db, &c.session, &c.sde, || c.world.online_pilots(), call, |value, outbox: crate::db::outbox::Outbox| crate::db::outbox::dispatch_world(value, outbox, &c.world)).await {
                    return r;
                }
            }
            if matches!(call.service, "calendarMgr" | "accessGroupBookmarkMgr") {
                if let Some(r) = fixed::social_early(call) { return r; }
            }
            if let Some(r) = clones::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = subscriptions::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = insurance::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = fleets::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = account::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = offices::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = bills::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = infinity_social::lookup_svc::dispatch(&c.db, &c.sde, call).await {
                return r;
            }
            if let Some(r) = alliances::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = corps::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = standings::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = ship::deployables::cyno::dispatch(c, call).await { return r; }
            if let Some(r) = ship::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = drones::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = fitting::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = expert_systems::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = skills::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = wars::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = fixed::social(call) {
                return r;
            }
            if let Some(r) = online_status::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = character::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = store::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = market::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = contracts::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = industry::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = missions::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = slash::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = hacking::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = mining::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = exploration::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = agency::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = fw_victory_point_mgr::dispatch(c, call) { return r; }
            if let Some(r) = npe::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = mail::root(c, call).await { return r; }
            if let Some(r) = infinity_social::mail::dispatch(&infinity_social::mail::runtime::Context { db: &c.db, sde: &c.sde, session: &c.session, runtime: c.world.as_ref(), user_id: c.login.user_id }, call).await {
                return r;
            }
            if let Some(r) = fixed::social_early(call) { return r; }
            if let Some(r) = map::dispatch(c, call).await { return r; }
            if let Some(r) = structure_directory::dispatch(call) { return r; }
            if let Some(r) = universe::dispatch(c, call).await {
                return r;
            }
            if let Some(r) = station::dispatch(c, call).await {
                return r;
            }
            warn!(target: "infinity_server::services",
                user = c.login.user_id,
                "UNHANDLED {}{}::{} args={} kwargs={}",
                if call.bound { "bound " } else { "" },
                call.service,
                call.method,
                short(&marshal::Value::Tuple(call.args.to_vec())),
                short(call.kwargs)
            );
            Ok(Value::None)
        }
    }
}

#[cfg(test)] pub(crate) mod tests;

#[cfg(all(test, feature = "tests-economy"))]
#[path = "wallets/tests.rs"]
mod wallets_tests;
#[cfg(all(test, feature = "tests-economy"))]
#[path = "plex_vault/tests.rs"]
mod plex_vault_tests;

#[cfg(all(test, feature = "tests-social"))]
#[path = "access_groups/tests.rs"]
mod access_groups_tests;
#[cfg(all(test, feature = "tests-services"))]
#[path = "lookup_svc/tests.rs"]
mod lookup_svc_tests;
#[cfg(all(test, feature = "tests-social"))]
#[path = "calendar/tests.rs"]
mod calendar_tests;
#[cfg(all(test, feature = "tests-social"))]
#[path = "orgs/tests.rs"]
mod orgs_tests;
