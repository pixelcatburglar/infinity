//! Real accounts, carrier/fighter rows and ordinary warp targets for service tests.
//! Every created id is recorded before the scenario runs so cleanup does not
//! have to find rows a commit may have moved or deleted.
use std::sync::Arc;

use infinity_core::consts::{CATEGORY_FIGHTER, FLAG_FIGHTER_BAY};

use infinity_storage::dao::items::loading::ItemQuery;
use crate::db::Db;
use infinity_sde::Sde;
use crate::services::tests::fixture;
use infinity_service::items::load_items;

// ponytail: Shared HOST is only for synchronous policy/admit/retained queries; eventrunner ends with its test runtime. Run these cases in their own process, not with other HOST initializers; broader coverage needs a shared lifecycle harness.
static CONTENT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
pub(in crate::services) fn run_isolated(name: &str) -> bool {
    const CHILD: &str = "INFINITY_FIGHTER_OWNER_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() { return false; }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name.split_once("::").expect("test module path").1, "--ignored", "--nocapture"]).env(CHILD, "1").status().unwrap();
    assert!(status.success(), "isolated fighter proof failed: {name}");
    true
}
pub(crate) struct Carrier {
    pub db: Db,
    pub sde: Arc<Sde>,
    pub account: i64,
    pub owner: i64,
    pub ship: i64,
    pub ship_type: i32,
    pub system: i64,
    pub fighter_type: i32,
    pub namespace: String,
    pub version: String,
    pub ids: std::sync::Mutex<Vec<i64>>,
}

impl Carrier {
    /// The same published fighter package the fixture initialized.
    pub(crate) fn policy(&self) -> crate::lua::content::PinnedPolicy {
        crate::lua::content_policy(crate::lua::content::fighters::NAMESPACE).unwrap()
    }

    pub(crate) async fn create() -> Self { Self::create_matching(None, false).await }

    pub(crate) async fn for_effect(effect: i32) -> Self { Self::create_matching(Some(effect), false).await }

    /// A real ordinary hull without intrinsic warp resistance, created through
    /// the same account, location and cleanup path as the controlling carrier.
    pub(crate) async fn for_warp_target(effect: i32) -> Self { Self::create_matching(Some(effect), true).await }

    async fn create_matching(effect: Option<i32>, ordinary_target: bool) -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        CONTENT.get_or_init(|| async {
            let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("fighter content configuration");
            config.lua.enabled = true;
            config.lua.scripts_dir = format!("{}/lua", env!("CARGO_MANIFEST_DIR"));
            assert!(config.lua.content_data_dir.as_ref().is_some_and(|dir| !dir.is_empty()), "published fighter content directory is required");
            let world = crate::space::World::new(db.clone(), sde.clone(), 1);
            let hub = crate::chat::Hub::new("fighter-test", db.clone(), world.clone());
            crate::lua::initialize_content(&config.lua, &db, &sde).await.unwrap();
            crate::lua::start(&config, &db, &sde, &world, &hub).await.unwrap();
        }).await;
        let policy = crate::lua::content_policy(crate::lua::content::fighters::NAMESPACE).unwrap();
        let _admitted = crate::lua::admit_content(&policy).unwrap();
        let location = if effect.is_none() {
            fixture::default_location(&sde)
        } else {
            sde.map.public_systems().filter(|system|
                !crate::services::crimewatch::empire_system(&sde, system.solar_system_id)
            ).find_map(|system| {
                let constellation = system.constellation_id?;
                let region = system.region_id?;
                sde.map.constellation(constellation)?;
                sde.map.region(region)?;
                Some(fixture::FixtureLocation { system: system.solar_system_id, constellation, region })
            }).expect("dedicated SDE must contain a non-empire public system with a complete ancestry")
        };
        let fighter_type = sde.types.iter().find(|kind| kind.category_id == Some(CATEGORY_FIGHTER)
            && kind.volume.is_some_and(|volume| volume.is_finite() && volume > 0.0)
            && crate::services::fit::fighters::class_of(&sde, kind.type_id).is_some()
            && crate::services::fit::fighters::squadron_size(&sde, kind.type_id).is_some_and(|size| size > 1 && size <= crate::space::fighters::resources::MAX_MEMBERS)
            && infinity_social::skills::requirements::requirements(&sde, kind.type_id).any(|(_, level)| level > 0)
            && policy.fighters().unwrap().carrier.iter().any(|spec| spec.type_id == kind.type_id
                && spec.slots.iter().any(|slot| match effect {
                    Some(effect) => slot.effect_id == effect,
                    None => slot.charges.is_some_and(|count| count > 1),
                }))).expect("published fighter satisfying the requested/default resource policy and prerequisites").type_id;
        let class = crate::services::fit::fighters::class_of(&sde, fighter_type).unwrap();
        let quantity = i64::try_from(crate::services::fit::fighters::squadron_size(&sde, fighter_type).unwrap()).unwrap() + 1;
        let capacity = infinity_service::item_volume::item_volume(&sde, fighter_type, false, quantity, None).unwrap();
        assert!(capacity.is_finite() && capacity > 0.0);
        let ship_type = if ordinary_target {
            use infinity_core::consts::{CATEGORY_SHIP, GROUP_CAPSULE, dogma::{ATTR_FIGHTER_CAPACITY, ATTR_MAX_VELOCITY, ATTR_WARP_SCRAMBLE_STATUS}};
            use crate::services::fit::{Fit};
            use infinity_dogma::Key;
            sde.types.iter().filter(|kind| kind.category_id == Some(CATEGORY_SHIP)
                && kind.published == Some(true) && kind.group_id != Some(GROUP_CAPSULE)
                && kind.attribute(ATTR_FIGHTER_CAPACITY).unwrap_or(0.0) <= 0.0)
                .filter(|kind| {
                    let fit = Fit::for_space_type(sde.clone(), kind.type_id, vec![]);
                    fit.dogma.value(Key::Ship, ATTR_WARP_SCRAMBLE_STATUS) == 0.0
                        && fit.dogma.value(Key::Ship, ATTR_MAX_VELOCITY) > 0.0
                        && crate::services::ship::fitted_warp_factor(&fit, Key::Ship).is_ok()
                }).map(|kind| kind.type_id).min().expect("published ordinary mobile hull without warp resistance")
        } else { fixture::fighter_carrier_type(&sde, class, 1) };
        let created = fixture::create(&db).await.unwrap();
        let system = location.system;
        let (ship, squadron) = db.transaction(|tx, _: &mut ()| {
            let sde = sde.clone();
            Box::pin(async move {
                infinity_storage::dao::characters::ship::location(tx, created.character, system, location.constellation, location.region).await?;
                let ship = infinity_storage::dao::items::creation::positioned(tx, ship_type, created.character, system, [0.0; 3]).await?;
                infinity_storage::dao::characters::selection::set_ship(tx, created.character, ship).await?;
                let squadron = if ordinary_target { None } else {
                    let slots = match class { crate::services::fit::fighters::FighterClass::Light => [1.0, 0.0, 0.0], crate::services::fit::fighters::FighterClass::Support => [0.0, 1.0, 0.0], crate::services::fit::fighters::FighterClass::Heavy => [0.0, 0.0, 1.0] };
                    for (name, value) in [("fighterCapacity", capacity), ("fighterTubes", 1.0), ("fighterLightSlots", slots[0]), ("fighterSupportSlots", slots[1]), ("fighterHeavySlots", slots[2])] {
                        let attribute = sde.dogma.attributes_by_name(name).next().expect(name).attribute_id;
                        assert!(infinity_storage::dao::items::dogma::set_override(tx, ship, attribute, value).await?, "{name}");
                    }
                    let squadron = infinity_storage::dao::items::creation::positioned(tx, fighter_type, created.character, ship, [0.0; 3]).await?;
                    tx.execute("UPDATE game.items SET flag_id=$2, singleton=false, quantity=$3 WHERE item_id=$1", &[&squadron, &FLAG_FIGHTER_BAY, &quantity]).await?;
                    Some(squadron)
                };
                Ok::<_, infinity_storage::Error>((ship, squadron))
            })
        }, |value, ()| async move { Ok(value) }).await.unwrap();
        let mut ids = vec![ship];
        ids.extend(squadron);
        let carrier = Self { db, sde, account: created.account, owner: created.character, ship, ship_type, system, fighter_type, namespace: policy.namespace().to_owned(), version: policy.version().to_owned(), ids: std::sync::Mutex::new(ids) };
        if !ordinary_target {
            for (skill, level) in infinity_social::skills::requirements::requirements(&carrier.sde, fighter_type) {
                carrier.set_skill(skill, level).await;
            }
        }
        carrier
    }

    pub(crate) async fn set_skill(&self, skill: i32, level: i32) {
        let rank = infinity_social::skills::training::skill_type(&self.sde, skill).rank;
        let points = infinity_social::skills::formulas::sp_for_level(rank, i64::from(level));
        infinity_storage::dao::skills::training::set_level(&self.db, self.owner, skill, level, points).await.unwrap();
    }

    pub(crate) async fn assert_untouched(&self, owner: i64) {
        let item = load_items(&self.db, &self.sde, ItemQuery::Id(self.source())).await.unwrap().pop().unwrap();
        assert_eq!((item.owner_id, item.location_id, item.flag_id, item.quantity), (owner, self.ship, FLAG_FIGHTER_BAY, i64::try_from(crate::services::fit::fighters::squadron_size(&self.sde, self.fighter_type).unwrap()).unwrap() + 1));
        assert!(infinity_storage::dao::fighters::tubes::list(&self.db, self.ship).await.unwrap().is_empty());
        assert!(infinity_storage::dao::fighters::read(&self.db, self.source()).await.unwrap().is_none());
        let members: i64 = self.db.query_one("SELECT count(*) AS count FROM game.fighter_members WHERE squadron_id=$1", &[&self.source()]).await.unwrap().get("count");
        assert_eq!(members, 0);
        let tube_items: i64 = self.db.query_one("SELECT count(*) AS count FROM game.items WHERE location_id=$1 AND flag_id=159", &[&self.ship]).await.unwrap().get("count");
        assert_eq!(tube_items, 0);
        assert!(self.db.query_opt("SELECT job_id FROM game.jobs WHERE job_id=$1", &[&crate::services::fighters::lifecycle::job_id(self.ship, 159)]).await.unwrap().is_none());
    }

    pub(crate) fn identity(&self) -> infinity_service::identity::Identity {
        infinity_service::identity::Identity { char_id: self.owner, ship_id: Some(self.ship), corp_id: 1, station_id: None, system_id: Some(self.system) }
    }

    pub(crate) fn world(&self, settings: &infinity_config::scheduler::SchedulerConfig) -> Arc<crate::space::World> {
        let world = crate::space::World::new(self.db.clone(), self.sde.clone(), 1);
        world.fighters().initialize_retry(settings.retry_base_secs).unwrap();
        world
    }

    pub(crate) fn source(&self) -> i64 { infinity_core::poison::lock_or_exit(self.ids.lock())[1] }

    pub(crate) fn record(&self, id: i64) { infinity_core::poison::lock_or_exit(self.ids.lock()).push(id); }

}

pub(in crate::services::fighters) fn assert_item_notices(received: &mut tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>, ids: &[i64]) {
    for &id in ids {
        let (name, args) = received.try_recv().unwrap();
        assert_eq!(name, "OnItemChange");
        assert_eq!(infinity_service::values::item_descriptor().get(&args[0], "itemID"), Some(marshal::Value::Int(id)));
    }
}

pub(in crate::services::fighters) async fn cleanup_gate(
    control: crate::services::inventory::npc_loot::tests::support::Control, held: bool,
    world: &crate::space::World, carrier: &Carrier, tag: &str, tables: &[&str],
) {
    if held { control.release().await; }
    world.fighters_drain().await;
    control.wait_backends().await;
    control.gate_uninstall(tag, tables).await;
    let mut driver = control.into_driver();
    crate::services::inventory::npc_loot::tests::support::wait_driver(&mut driver).await;
    cleanup(carrier).await;
}

pub(crate) async fn cleanup(carrier: &Carrier) {
    let mut ids = infinity_core::poison::lock_or_exit(carrier.ids.lock()).clone();
    for row in infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap() {
        if let Some(id) = row.squadron_id { if !ids.contains(&id) { ids.push(id); } }
    }
    carrier.db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&crate::services::fighters::lifecycle::job_id(carrier.ship, 159)]).await.unwrap();
    carrier.db.execute("DELETE FROM game.fighter_tubes WHERE controller_ship_id=$1 OR squadron_id=ANY($2)", &[&carrier.ship, &ids]).await.unwrap();
    carrier.db.execute("DELETE FROM game.fighter_squadrons WHERE item_id=ANY($1)", &[&ids]).await.unwrap();
    carrier.db.transaction(|tx, _: &mut ()| {
        let account = carrier.account;
        let owner = carrier.owner;
        Box::pin(async move { fixture::cleanup_progress(tx, &[account, owner], &[owner]).await })
    }, |(), ()| async move { Ok(()) }).await.unwrap();
    carrier.db.execute("DELETE FROM game.items WHERE item_id=ANY($1) OR location_id=ANY($1)", &[&ids]).await.unwrap();
    carrier.db.execute("DELETE FROM game.skills WHERE character_id=$1", &[&carrier.owner]).await.unwrap();
    carrier.db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&carrier.owner]).await.unwrap();
    carrier.db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&carrier.account]).await.unwrap();
}
pub(crate) async fn bind_launch_pilot(world: &crate::space::World, carrier: &Carrier, sender: crate::space::NotifyTx) -> std::sync::Arc<crate::space::containment::PilotBinding> {
    world.register_pilot(carrier.owner, sender.clone());
    let binding = world.bind_pilot(carrier.owner, sender, None, None).unwrap();
    world.set_online_session(carrier.owner, Some(infinity_core::session::OnlineSession { corp_account_key: None, character_id: carrier.owner, user_id: Some(carrier.account), session_id: 1, ship_id: Some(carrier.ship), station_id: None, system_id: Some(carrier.system), corporation_id: Some(1), alliance_id: None, faction_id: None, fleet_id: None, role: 0, corporation_role: 0 }));
    world.system(carrier.system).await.unwrap();
    let cold = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let sun_warp_in = world.with(carrier.system, {
        let sde = carrier.sde.clone();
        move |s| s.balls()
            .filter(|ball| sde.types.get(ball.type_id).and_then(|kind| kind.group_id) == Some(infinity_core::consts::GROUP_SUN))
            .min_by_key(|ball| ball.id)
            .and_then(|sun| s.warp_in(sun.id))
    }).await.unwrap().expect("sun warp-in point");
    assert!(infinity_storage::dao::items::boarding::position_moved(&carrier.db, carrier.ship, carrier.owner, carrier.system, sun_warp_in).await.unwrap(), "carrier hull position write");
    let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: carrier.ship, type_id: carrier.ship_type, owner_id: carrier.owner, corporation_id: 1, alliance_id: -1, pos: sun_warp_in };
    let mut prepared = crate::services::ship::balls::piloted(&carrier.db, carrier.sde.clone(), &row, carrier.owner, 0.0).await.unwrap();
    crate::services::ship::balls::bind_law(&mut prepared, world, &cold).await.unwrap();
    let owner = carrier.owner;
    let ship = carrier.ship;
    let sender = binding.sender().clone();
    world.with(carrier.system, move |system| { prepared.install(system, |system, ball| system.add_ship(ball)); assert!(system.pilot_ball(owner).is_some_and(|ball| ball.id == ship) && system.pilot_sender(owner).is_some_and(|current| current.same_channel(&sender))); }).await.unwrap();
    drop(cold);
    assert!(world.online_session(carrier.owner).is_some_and(|session| session.ship_id == Some(carrier.ship) && session.system_id == Some(carrier.system)));
    binding
}

pub(in crate::services::fighters) async fn wait_until(deadline: i64) {
    while infinity_core::time::filetime_now() < deadline { tokio::time::sleep(std::time::Duration::from_millis(10)).await; }
}

pub(in crate::services::fighters) async fn finish_task(carrier: &Carrier, world: &Arc<crate::space::World>, flag: i64) -> crate::services::fighters::lifecycle::OwnedTask {
    use crate::services::fighters::lifecycle;
    let id = lifecycle::job_id(carrier.ship, flag as i32);
    let row = carrier.db.query_one("SELECT kind,due_at,payload FROM game.jobs WHERE job_id=$1", &[&id]).await.unwrap();
    let payload: String = row.get("payload");
    let task: lifecycle::OwnedTask = serde_json::from_str(&payload).unwrap();
    let job = infinity_storage::jobs::Job { id, kind: row.get("kind"), due_at: row.get("due_at"), payload };
    wait_until(task.deadline).await;
    lifecycle::handle(carrier.db.clone(), world.clone(), job).await.unwrap();
    task
}

/// Load, complete load, launch and complete launch one real in-space squadron.
/// Shared by the recall proofs so the durable preparation is not duplicated.
pub(crate) async fn launch_in_space(carrier: &Carrier, world: &std::sync::Arc<crate::space::World>, flag: i64) -> i64 {
    let bound = crate::services::fighters::load(&carrier.identity(), &carrier.db, world.as_ref(), &carrier.sde, carrier.source(), flag, carrier.policy()).await.unwrap();
    carrier.record(bound.squadron);
    finish_task(carrier, world, flag).await;
    crate::services::fighters::launch(&carrier.identity(), &carrier.db, world.as_ref(), &carrier.sde, &[flag]).await.unwrap();
    finish_task(carrier, world, flag).await;
    bound.squadron
}

