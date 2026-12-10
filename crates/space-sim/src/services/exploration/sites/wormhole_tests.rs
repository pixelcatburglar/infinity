//! Real wormhole jumps: fitted mass, rollback refusals and the last-mass race.
//! Requires the normal ship fixtures and a dedicated database with the real SDE.
#![cfg(feature = "tests-ships")]
use super::*;
use crate::services::tests::fixture::{self, ShipFixture, ShipItemSpec, ShipLocation};
use infinity_core::consts::{FLAG_RIG_FIRST, CATEGORY_SHIP, dogma::{ATTR_MASS, ATTR_RIG_SLOTS}};

struct Scene {
    db: Db,
    sde: Arc<Sde>,
    world: Arc<World>,
    system: i64,
    dest: i64,
    pilots: Vec<ShipFixture>,
    connection: Option<(i64, i64)>,
}

struct Pilot {
    client: Client,
    _peer: tokio::net::TcpStream,
    character: i64,
    ship: i64,
    base: f64,
    mass: f64,
}

impl Scene {
    async fn new() -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let world = World::new(db.clone(), sde.clone(), 1);
        let mut systems = sde.map.systems().filter(|s| s.constellation_id.is_some() && s.region_id.is_some()
            && s.security.is_some_and(|security| security >= infinity_config::game().crimewatch.highsec_threshold));
        let system = systems.next().unwrap().solar_system_id;
        let dest = systems.next().unwrap().solar_system_id;
        drop(systems);
        Self { db, sde, world, system, dest, pilots: Vec::new(), connection: None }
    }

    async fn pilot(&mut self, rigged: bool) -> Pilot {
        // SDE rigSize and the dedicated Higgs Anchor rig group are fixture selectors.
        const RIG_SIZE: i32 = 1547;
        const GROUP_HIGGS_ANCHOR: i32 = 1308;
        let hull = self.sde.types.iter().find(|t| t.published == Some(true)
            && t.category_id == Some(CATEGORY_SHIP)
            && t.attribute(ATTR_RIG_SLOTS).is_some_and(|v| v > 0.0)
            && t.attribute(RIG_SIZE).is_some_and(|v| v > 0.0)
            && t.fit_attribute(ATTR_MASS).is_some_and(|v| v.is_finite() && v > 0.0))
            .expect("published hull with rig slots and physical mass");
        let (hull, base, size) = (hull.type_id, hull.fit_attribute(ATTR_MASS).unwrap(), hull.attribute(RIG_SIZE).unwrap());
        let items = if rigged {
            let rig = self.sde.types.iter().find(|t| t.published == Some(true)
                && t.group_id == Some(GROUP_HIGGS_ANCHOR) && t.attribute(RIG_SIZE) == Some(size))
                .expect("published Higgs Anchor matching the real hull's rig size").type_id;
            vec![ShipItemSpec { type_id: rig, flag_id: FLAG_RIG_FIRST, quantity: 1,
                singleton: true, online: true, attributes: &[] }]
        } else { Vec::new() };
        // The shared creation transaction allocates the real assembly serial;
        // retain its cleanup handle before installing anything in the actor.
        let created = fixture::create_ship(&self.db, hull, ShipLocation::Space { system: self.system }, &items).await.unwrap();
        let (account, character, ship) = (created.account, created.character, created.ship);
        self.pilots.push(created);
        let cfg = Arc::new(infinity_config::Config::default());
        let login = crate::handshake::Login { user_id: account, user_name: "test".into(), role: 0,
            client_id: character, session_id: character, language_id: "EN".into() };
        let (_listener, peer, mut client) = crate::services::tests::connected_client(
            self.db.clone(), self.sde.clone(), self.world.clone(), cfg, login).await;
        client.session.apply(vec![("charid", Value::Int(character)), ("corpid", Value::Int(1)),
            ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(self.system)), ("solarsystemid2", Value::Int(self.system))]);
        self.world.system(self.system).await.unwrap();
        let row = infinity_storage::dao::items::space_ships::FreeShip {
            item_id: ship, type_id: hull, owner_id: character, corporation_id: 1, alliance_id: -1,
            pos: [fixture::space_arena_x(&self.sde, self.system), 0.0, 0.0],
        };
        let prepared = crate::services::ship::balls::piloted(&self.db, self.sde.clone(), &row, character, 0.0).await.unwrap();
        self.world.with(self.system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        fixture::bind_cold(&self.world, self.system, hull, &[(character, ship)]).await;
        self.world.register_pilot(character, client.notify_tx.clone());
        self.world.set_online_session(character, infinity_core::session::OnlineSession::from_session(&client.session));
        let mass = self.world.with(self.system, move |s| s.with_combat_fit(ship, |fit, key, _|
            fit.dogma.value(key, ATTR_MASS))).await.unwrap().unwrap();
        if rigged { assert!(mass > base, "the real fitted rig must increase mass: {mass} > {base}"); }
        Pilot { client, _peer: peer, character, ship, base, mass }
    }

    async fn pair(&mut self, pilot: &Pilot, mass_max: f64, jump_mass: f64) -> (i64, i64) {
        self.world.system(self.dest).await.unwrap();
        let center = self.world.ball(self.system, pilot.ship).await.unwrap().pos;
        let mut taken = HashSet::new();
        let (mut a, mut b) = {
            let _allocation = load_lock().lock().await;
            let ids = infinity_storage::dao::exploration::reserve_site_ids(&self.db, 2).await.unwrap();
            (
                new_site(ids[0], self.system, center, Kind::Signature, STRENGTH_WORMHOLE, WORMHOLE_SCAN_EASE, &mut taken),
                new_site(ids[1], self.dest, center, Kind::Signature, STRENGTH_WORMHOLE, WORMHOLE_SCAN_EASE, &mut taken),
            )
        };
        assert_ne!(a.id, b.id, "a connection requires two distinct allocated endpoints");
        let wormhole = |other, dest_system| Wormhole { type_id: TYPE_K162, dest_system, dest_class: 7, other,
            born: filetime_now(), life_minutes: 60.0, mass_max, mass_used: 0.0, jump_mass, nebula: 0 };
        a.wormhole = Some(wormhole(b.id, self.dest));
        b.wormhole = Some(wormhole(a.id, self.system));
        // Track exact IDs before either persistence or publication can fail.
        self.connection = Some((a.id, b.id));
        self.db.transaction(|tx, _: &mut ()| {
            let (a, b) = (a.clone(), b.clone());
            Box::pin(async move { save_site(tx, &a).await?; save_site(tx, &b).await })
        }, |(), ()| async { Ok::<_, CallError>(()) }).await.unwrap();
        let ids = (a.id, b.id);
        {
            let mut st = state();
            st.sites.insert(a.id, a);
            st.sites.insert(b.id, b);
            st.loaded.extend([self.system, self.dest]);
        }
        ensure_wormhole_ball(&self.db, &self.world, ids.0).await.unwrap();
        ensure_wormhole_ball(&self.db, &self.world, ids.1).await.unwrap();
        ids
    }

    async fn persisted(&self, pilot: &Pilot) -> (i64, i64) {
        let row = self.db.query_one("SELECT i.location_id, c.solar_system_id FROM game.items i JOIN game.characters c ON c.character_id=$2 WHERE i.item_id=$1", &[&pilot.ship, &pilot.character]).await.unwrap();
        (row.get("location_id"), row.get("solar_system_id"))
    }

    async fn jump_events(&self) -> Vec<i64> {
        let characters: Vec<_> = self.pilots.iter().map(|p| p.character).collect();
        self.db.query("SELECT source_key FROM game.progress_events WHERE kind='Jumped' AND subject_character_id=ANY($1)", &[&characters])
            .await.unwrap().iter().map(|r| r.get::<_, String>("source_key").strip_prefix("Jumped:").unwrap().parse().unwrap()).collect()
    }

    async fn cleanup(self) {
        if let Some((a, b)) = self.connection {
            self.db.transaction(|tx, _: &mut ()| Box::pin(async move {
                infinity_storage::dao::exploration::delete_sites(tx, &mut vec![a, b]).await
            }), |(), ()| async { Ok::<_, infinity_storage::Error>(()) }).await.unwrap();
            for (id, system) in [(a, self.system), (b, self.dest)] {
                state().sites.remove(&id);
                self.world.destroy_ball(system, id).await;
            }
        }
        let events = self.jump_events().await;
        self.db.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id=ANY($2)", &[&(infinity_storage::dao::map_telemetry::EventSource::JumpOccurrence as i16), &events]).await.unwrap();
        for pilot in self.pilots {
            state().polarized.retain(|(character, _), _| *character != pilot.character);
            fixture::cleanup_ship(&self.db, Some(&self.world), pilot).await.unwrap();
        }
    }
}

async fn jump(client: &mut Client, endpoint: i64) -> CallResult {
    let args = [Value::Int(endpoint)];
    let kwargs = Value::None;
    let call = Call { request: None, service: "wormholeMgr", method: "WormholeJump", args: &args,
        kwargs: &kwargs, bound: false, bind_params: None };
    super::super::wormhole_mgr::dispatch(client, &call).await.unwrap()
}

fn assert_refusal(result: CallResult, text: String) {
    let Err(CallError::User { msg, dict }) = result else { panic!("expected named business refusal: {result:?}") };
    assert_eq!(msg, messages::MSG_CUSTOM_NOTIFY);
    assert_eq!(dict, vec![("notify".to_owned(), Value::unicode(text))]);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn fitted_mass_commits_both_endpoints_and_return_is_polarized() {
    let mut scene = Scene::new().await;
    let outcome = crate::tests::catch_scenario(async {
        let mut pilot = scene.pilot(true).await;
        let mass = pilot.mass;
        let (a, b) = scene.pair(&pilot, mass * 1.5, mass * 2.0).await;
        jump(&mut pilot.client, a).await.unwrap();
        assert_eq!(scene.persisted(&pilot).await, (scene.dest, scene.dest));
        assert_eq!(pilot.client.session.int("solarsystemid"), Some(scene.dest));
        for id in [a, b] {
            let row = infinity_storage::dao::exploration::lock_site(&scene.db, id).await.unwrap().unwrap();
            assert_eq!(row.wormhole.unwrap().mass_used, mass);
            assert_eq!(state().sites[&id].wormhole.as_ref().unwrap().mass_used, mass);
            let system = if id == a { scene.system } else { scene.dest };
            let ball = scene.world.ball(system, id).await.unwrap();
            assert!(ball.slim.contains(&("wormholeSize", Value::Float(0.7))));
        }
        assert!(polarization(pilot.character, b).is_some());
        assert_refusal(jump(&mut pilot.client, b).await, messages::WORMHOLE_POLARIZED_FOR_SHIP.to_owned());
        assert_eq!(scene.persisted(&pilot).await, (scene.dest, scene.dest));
        assert_eq!(scene.jump_events().await.len(), 1);
        let entered = crate::db::outbox::tests::events(&scene.db, "WormholeEntered", pilot.character).await;
        assert!(matches!(&entered[..], [crate::lua::events::GameEvent::WormholeEntered {
            wormhole_id, from_system_id, to_system_id, ..
        }] if *wormhole_id == a && *from_system_id == scene.system && *to_system_id == scene.dest));
        assert!(crate::db::outbox::tests::events(&scene.db, "StargateJumped", pilot.character).await.is_empty(),
            "wormhole transit must not increment gate-only statistics");
    }).await;
    scene.cleanup().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn fitted_higgs_mass_refuses_without_location_budget_or_polarization_change() {
    let mut scene = Scene::new().await;
    let outcome = crate::tests::catch_scenario(async {
        let mut pilot = scene.pilot(true).await;
        let limit = (pilot.base + pilot.mass) / 2.0;
        assert!(pilot.base < limit && pilot.mass > limit, "base hull would pass but equipped ship must not");
        let (a, b) = scene.pair(&pilot, pilot.mass * 4.0, limit).await;
        assert_refusal(jump(&mut pilot.client, a).await, messages::wormhole_mass_limit(kg_to_tonnes(limit)));
        assert_eq!(scene.persisted(&pilot).await, (scene.system, scene.system));
        assert_eq!(pilot.client.session.int("solarsystemid"), Some(scene.system));
        assert!(polarization(pilot.character, a).is_none());
        let ship = pilot.ship;
        assert_eq!(scene.world.with(scene.system, move |s| s.combat_phase(ship)).await.unwrap(), Some(crate::space::combat::CombatPhase::Live));
        for id in [a, b] {
            assert_eq!(infinity_storage::dao::exploration::lock_site(&scene.db, id).await.unwrap().unwrap().wormhole.unwrap().mass_used, 0.0);
        }
        assert!(scene.jump_events().await.is_empty());
    }).await;
    scene.cleanup().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn concurrent_last_mass_jump_commits_one_pilot_and_collapses_both_endpoints() {
    let mut scene = Scene::new().await;
    let outcome = crate::tests::catch_scenario(async {
        let mut first = scene.pilot(false).await;
        let mut second = scene.pilot(false).await;
        let mass = first.mass.min(second.mass);
        let (a, b) = scene.pair(&first, mass / 2.0, mass * 4.0).await;
        let (updates_tx, mut updates) = tokio::sync::mpsc::unbounded_channel();
        scene.world.register_pilot(first.character, updates_tx);
        scene.world.set_online_session(first.character, infinity_core::session::OnlineSession::from_session(&first.client.session));
        let (first_result, second_result) = tokio::join!(jump(&mut first.client, a), jump(&mut second.client, a));
        assert_ne!(first_result.is_ok(), second_result.is_ok(), "exactly one final-mass transfer can commit");
        for (pilot, won) in [(&first, first_result.is_ok()), (&second, second_result.is_ok())] {
            let system = if won { scene.dest } else { scene.system };
            assert_eq!(scene.persisted(pilot).await, (system, system));
            assert_eq!(pilot.client.session.int("solarsystemid"), Some(system));
            assert_eq!(state().polarized.contains_key(&(pilot.character, a.min(b))), won);
        }
        for (endpoint, system) in [(a, scene.system), (b, scene.dest)] {
            assert!(infinity_storage::dao::exploration::lock_site(&scene.db, endpoint).await.unwrap().is_none());
            assert!(!state().sites.contains_key(&endpoint));
            assert!(scene.world.ball(system, endpoint).await.is_none());
        }
        assert_eq!(scene.jump_events().await.len(), 1);
        let mut removed_from_scanner = false;
        while let Ok((event, args)) = updates.try_recv() {
            removed_from_scanner |= event == "OnSignalTrackerSignatureUpdate"
                && args.get(2).and_then(Value::items).is_some_and(|ids| ids.contains(&Value::Int(a)));
        }
        assert!(removed_from_scanner, "committed collapse must notify the source scanner");
    }).await;
    scene.cleanup().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
