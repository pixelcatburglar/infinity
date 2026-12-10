use crate::db::Db;
#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
use std::{collections::HashSet, sync::Arc};
#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
use marshal::Value;
#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
use infinity_core::{consts::{*, dogma::*}};
#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
use crate::{db::outbox::Outbox};
#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
use infinity_service::call::{Call, CallResult};
#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
use crate::{client::Client, handshake::Login, space::{Ball, WarpState, World, MODE_STOP}};
use infinity_sde::Sde;
#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
use infinity_config::Config;
#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
use infinity_wire::conn::Conn;

/// Wait for the allocation transaction for this exact fixture account to settle.
#[cfg(feature = "tests-ships")]
pub(in crate::services) async fn allocation_fence(tx: &crate::db::Transaction<'_>, account: i64) -> Result<(), infinity_storage::Error> {
    let key = format!("test-fixture-allocation:{account}");
    tx.query_one("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))", &[&key]).await?;
    Ok(())
}

#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
pub(in crate::services) fn gate_pairs(sde: &Sde) -> impl Iterator<Item = (i64, i64, i64, i64)> + '_ {
    sde.map.all_celestials().filter_map(|celestial| {
        let gate = sde.map.stargate(celestial.item_id)?;
        let (source, destination, to) = (gate.solar_system_id?, gate.dest_solar_system_id?, gate.dest_stargate_id?);
        let target = sde.map.celestial(to)?;
        let geometry = |c: &infinity_sde::map::Celestial| c.x.is_some() && c.y.is_some() && c.z.is_some()
            && c.type_id.and_then(|id| i32::try_from(id).ok()).and_then(|id| sde.types.get(id)).is_some()
            && f64::from(sde.celestial_radius(c)).is_finite();
        let ancestry = sde.map.system(destination).is_some_and(|s| s.constellation_id.is_some() && s.region_id.is_some());
        (source != destination && geometry(celestial) && geometry(target) && ancestry).then_some((celestial.item_id, to, source, destination))
    })
}

#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
pub(crate) struct Fixture {
    pub db: Db,
    pub sde: Arc<Sde>,
    pub world: Arc<World>,
    pub client: Client,
    pub owner: i64,
    pub account: i64,
    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-services"))]
    pub ship: i64,
    pub system: i64,
    _peer: tokio::net::TcpStream,
    real_system: bool,
    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space"))]
    baseline_progress_owners: HashSet<i64>,
}

#[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
pub(in crate::services) async fn train_drone(db: &Db, sde: &Arc<Sde>, world: &Arc<World>, owner: i64, type_id: i32) {
    use std::collections::BTreeMap;
    let drone = sde.types.get(type_id).unwrap();
    let skill = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SKILL) && t.effects().iter().any(|e| e.effect_id == 316)).expect("Drones skill effect").type_id;
    let mut levels = BTreeMap::from([(skill, 5)]);
    for (&skill_attr, level_attr) in ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS) {
        let id = drone.attribute(skill_attr).unwrap_or(0.0) as i32;
        let level = drone.attribute(level_attr).unwrap_or(0.0) as i32;
        if id > 0 { levels.entry(id).and_modify(|v| *v = (*v).max(level)).or_insert(level); }
    }
    let levels: Vec<_> = levels.into_iter().collect();
    let now = infinity_core::time::filetime_now();
    let _lock = infinity_economy::market::lock().await;
    let fences = crate::services::effects::online::capture_online_fences(world, &[owner]).await;
    db.transaction(|tx, outbox: &mut Outbox<crate::services::effects::online::OnlineChanged>| {
        let levels = levels.clone();
        let sde = sde.clone();
        let fences = fences.clone();
        Box::pin(async move { infinity_social::skills::gm::apply_tx(tx, outbox, &sde, &fences, owner, infinity_social::skills::gm::Change::Set(levels), now).await })
    }, |value, outbox| async move {
        let result = crate::services::effects::online::dispatch_changed_world(value, outbox, world);
        crate::scheduler::wake();
        result
    }).await.ok().expect("train drone skills");
}

#[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
impl Fixture {
    #[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
    pub(in crate::services) async fn call(&mut self, service: &str, method: &str, args: &[Value]) -> CallResult {
        let params = if service == "ship" { Value::tuple([Value::Int(self.system), Value::Int(5)]) } else { Value::Int(self.system) };
        let kwargs = Value::None;
        let call = Call { request: None, service, method, args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
        if service == "ship" { crate::services::ship::dispatch(&mut self.client, &call).await.unwrap() }
        else { crate::services::drones::dispatch(&mut self.client, &call).await.unwrap() }
    }


    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space"))]
    pub(crate) async fn add_pilot(&mut self) -> (i64, i64) {
        self.add_pilot_with_signature(None).await
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space"))]
    pub(in crate::services) async fn add_pilot_with_signature(&mut self, signature: Option<f64>) -> (i64, i64) {
        let account = self.account;
        let system = self.system;
        let home = self.sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().station_id;
        let ship_type = self.world.ball(system, self.ship).await.unwrap().type_id;
        let baseline_progress_owners = self.baseline_progress_owners.clone();
        let (owner, ship) = self.db.transaction(|tx, _: &mut ()| {
            let baseline_progress_owners = baseline_progress_owners.clone();
            Box::pin(async move {
            let owner = loop {
                let id: i64 = tx.query_one("SELECT nextval('game.characters_character_id_seq') AS id", &[]).await?.get("id");
                if !baseline_progress_owners.contains(&id) { break id; }
            };
            tx.execute("INSERT INTO game.characters (character_id,user_id,name,race_id,bloodline_id,gender_id,corporation_id,solar_system_id,home_station_id) VALUES ($1,$2,'drone-acceptance-' || gen_random_uuid()::text,1,1,1,1,$3,$4)", &[&owner, &account, &system, &home]).await?;
            let ship = infinity_storage::dao::items::creation::positioned(tx, ship_type, owner, system, [0.0; 3]).await?;
            infinity_storage::dao::characters::selection::set_ship(tx, owner, ship).await?;
            Ok::<_, infinity_storage::Error>((owner, ship))
            })
        }, |result, ()| async move { Ok(result) }).await.unwrap();
        if let Some(signature) = signature {
            self.set(ship, ATTR_SIGNATURE_RADIUS, signature).await;
        }
        let mut ball = self.world.ball(system, self.ship).await.unwrap();
        ball.id = ship;
        ball.owner_id = owner;
        ball.char_id = Some(owner);
        if signature.is_some() { ball.signature_radius = signature; }
        self.world.add_ship(system, ball).await.unwrap();
        let fit = crate::services::fit::Fit::load(&self.db, self.sde.clone(), owner, ship).await.ok().expect("load pilot fit");
        let condition = crate::services::combat::prepare_condition_with_fit(&self.db, ship, &fit.dogma).await.ok().expect("load pilot condition");
        self.world.with(system, move |s| s.install_condition(ship, condition.into_condition(), fit)).await.expect("pilot system");
        crate::services::tests::fixture::bind_cold(&self.world, system, ship_type, &[(owner, ship)]).await;
        (owner, ship)
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-slash"))]
    pub(in crate::services) async fn new() -> Self {
        Self::create(false, false, &[]).await
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-economy"))]
    pub(in crate::services) async fn with_hold_attributes(attributes: &[i32]) -> Self {
        Self::create(false, false, attributes).await
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-space", feature = "tests-effects", feature = "tests-services", feature = "tests-ships", feature = "tests-slash"))]
    pub(crate) async fn real_system() -> Self {
        Self::create(true, false, &[]).await
    }

    #[cfg(feature = "tests-ships")]
    pub(in crate::services) async fn real_system_with_hold_attributes(attributes: &[i32]) -> Self {
        Self::create(true, false, attributes).await
    }

    /// Use the same real-system admission and custody fixture with a supplied
    /// published hull; no dogma overrides make an unsuitable hull fit.
    #[cfg(all(feature = "tests-content", feature = "tests-ships", feature = "tests-combat"))]
    pub(in crate::services) async fn real_system_with_ship_type(ship_type: i32) -> Self {
        crate::tests::init_config();
        Self::create_with_database(true, false, &[], crate::tests::database::test_database(),
            false, &[], None, false, None, Some(ship_type)).await
    }

    #[cfg(feature = "tests-combat")]
    pub(in crate::services) async fn low_security_system() -> Self {
        Self::create(true, true, &[]).await
    }
    #[cfg(feature = "tests-combat")]
    pub(in crate::services) async fn real_system_with_station(excluded_groups: &[i32], maintenance_host: Option<fn(&Sde) -> (i32, f64)>, require_gate: bool) -> Self {
        crate::tests::init_config();
        Self::create_with_database(true, false, &[], crate::tests::database::test_database(), true, excluded_groups, maintenance_host, require_gate, None, None).await
    }

    /// Hand off allocated fixture identities before the owning transaction can commit.
    #[cfg(feature = "tests-ships")]
    pub(in crate::services) async fn real_system_with_keys(keys: std::sync::mpsc::Sender<(i64, i64, i64)>) -> Self {
        crate::tests::init_config();
        Self::create_with_database(true, false, &[], crate::tests::database::test_database(), false, &[], None, false, Some(keys), None).await
    }


    /// Move into ordinary non-empire known space, outside Pochven and Zarzakh.
    /// The source canonical condition and live phase are installed unchanged.
    #[cfg(any(feature = "tests-space", feature = "tests-ships"))]
    pub(crate) async fn relocate_legal(&mut self) {
        // SDE mapRegions: Pochven is restricted space despite its negative security.
        const POCHVEN_REGION: i64 = 10000070;
        let destination = self.sde.map.systems().find(|system| {
            system.security.is_some_and(|security| security.is_finite() && security <= 0.0)
                && (KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&system.solar_system_id)
                && system.solar_system_id != ZARZAKH_SYSTEM_ID
                && system.constellation_id.is_some()
                && system.region_id.is_some_and(|region| region != POCHVEN_REGION)
        }).expect("non-empire system").solar_system_id;
        let home = self.sde.map.system(destination).unwrap();
        let (constellation_id, region_id) = (home.constellation_id.unwrap(), home.region_id.unwrap());
        let (owner, ship, source) = (self.owner, self.ship, self.system);
        let condition = self.world.with(source, move |system| {
            let snapshot = system.combat_condition_snapshot(ship).expect("source canonical condition");
            assert_eq!(system.combat_phase(ship), Some(crate::space::combat::CombatPhase::Live));
            snapshot
        }).await.unwrap();
        let ball = self.world.remove_ball(source, ship).await.expect("fixture hull");
        self.db.transaction(|tx, _: &mut ()| Box::pin(async move {
            let rows = tx.execute("UPDATE game.items SET location_id=$2 WHERE item_id=$1 AND owner_id=$3 AND location_id=$4 AND singleton", &[&ship, &destination, &owner, &source]).await?;
            assert_eq!(rows, 1);
            assert!(infinity_storage::dao::characters::ship::relocate(tx, owner, ship, None, source, None, destination, constellation_id, region_id).await?);
            Ok::<(), infinity_storage::Error>(())
        }), |value, ()| async move { Ok(value) }).await.unwrap();
        self.world.add_ship(destination, ball).await.unwrap();
        let fit = crate::services::fit::Fit::load(&self.db, self.sde.clone(), owner, ship).await.unwrap();
        self.world.with(destination, move |system| {
            system.install_condition(ship, condition.single().expect("ordinary fixture hull").clone(), fit);
            assert_eq!(system.combat_phase(ship), Some(crate::space::combat::CombatPhase::Live));
        }).await.unwrap();
        self.system = destination;
        self.client.session.apply(vec![("solarsystemid", Value::Int(destination)), ("solarsystemid2", Value::Int(destination)), ("constellationid", Value::Int(constellation_id)), ("regionid", Value::Int(region_id))]);
    }
    #[cfg(feature = "tests-effects")]
    pub(in crate::services) async fn with_database_config(config: infinity_config::deployment::DatabaseConfig) -> Self {
        crate::tests::init_config();
        Self::create_with_database(false, false, &[], config, false, &[], None, false, None, None).await
    }


    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
    async fn create(real_system: bool, low_security: bool, required_hold_attributes: &[i32]) -> Self {
        crate::tests::init_config();
        let config = crate::tests::database::test_database();
        Box::pin(Self::create_with_database(real_system, low_security, required_hold_attributes, config, false, &[], None, false, None, None)).await
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
    async fn create_with_database(real_system: bool, low_security: bool, required_hold_attributes: &[i32], config: infinity_config::deployment::DatabaseConfig, require_station: bool, excluded_groups: &[i32], maintenance_host: Option<fn(&Sde) -> (i32, f64)>, require_gate: bool, keys: Option<std::sync::mpsc::Sender<(i64, i64, i64)>>, requested_hull: Option<i32>) -> Self {
        let db = Db::connect(&config).await.unwrap();
        let sde = Arc::new(Box::pin(crate::sde::load(&db)).await.unwrap());
        let maintenance_host = maintenance_host.map(|select| select(&sde));
        let gate_systems = require_gate.then(|| gate_pairs(&sde).map(|(_, _, source, _)| source).collect::<HashSet<_>>());
        let home = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().station_id;
        // Startup can rewind identity sequences past deleted characters whose journal rows remain.
        let mut baseline_progress_owners = HashSet::new();
        for row in db.query("SELECT subject_character_id, payload->'WalletChanged'->>'owner_id' AS wallet_owner FROM game.progress_events", &[]).await.unwrap() {
            if let Some(id) = row.get::<_, Option<i64>>("subject_character_id") { baseline_progress_owners.insert(id); }
            if let Some(id) = row.get::<_, Option<String>>("wallet_owner").and_then(|id| id.parse().ok()) { baseline_progress_owners.insert(id); }
        }
        let selected_system = if require_station {
            Some(sde.map.stations().filter(|station| sde.map.celestial(station.station_id).is_some_and(|c| c.x.is_some() && c.y.is_some() && c.z.is_some()))
                .filter_map(|station| station.solar_system_id.and_then(|id| sde.map.system(id)))
                .filter(|s| gate_systems.as_ref().is_none_or(|systems| systems.contains(&s.solar_system_id)))
                .filter(|s| s.security.is_some_and(|security| security >= infinity_config::game().crimewatch.highsec_threshold))
                .min_by(|a, b| a.security.unwrap().total_cmp(&b.security.unwrap()))
                .expect("SDE high-security system with station").solar_system_id)
        } else {
            real_system.then(|| sde.map.systems()
                .filter(|s| s.security.is_some_and(|security| if low_security {
                    security > 0.0 && security < infinity_config::game().crimewatch.highsec_threshold
                } else { security >= infinity_config::game().crimewatch.highsec_threshold }))
                .min_by(|a, b| a.security.unwrap().total_cmp(&b.security.unwrap()))
                .expect("SDE system in the requested security class").solar_system_id)
        };
        let ship_type = sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_SHIP)
            && requested_hull.is_none_or(|type_id| t.type_id == type_id)
            && t.group_id.is_some_and(|group| sde.repairable_ship.enters_recovery(t.type_id, group, CATEGORY_SHIP)
                && !sde.repairable_ship.unrepairable(CATEGORY_SHIP, group, t.type_id))
            && (!require_station || t.group_id.is_some_and(|group| !excluded_groups.contains(&group)))
            && maintenance_host.is_none_or(|(host, capacity)| t.type_id != host && t.group_id != Some(GROUP_CAPSULE)
                && t.volume.is_some_and(|volume| volume.is_finite() && volume > 0.0 && volume <= capacity)
                && crate::services::inventory::holds::accepts(&sde, FLAG_SHIP_HANGAR, t.type_id)
                && crate::services::ship::balls::radius(&sde, t.type_id).is_ok() && sde.is_tradable(t.type_id))
            && required_hold_attributes.iter().all(|attr| t.attribute(*attr).is_some_and(|v| v.is_finite() && v > 0.0))
            && (!real_system || [ATTR_SIGNATURE_RADIUS, ATTR_AGILITY, ATTR_MAX_VELOCITY, ATTR_MASS].iter()
                .all(|attr| t.fit_attribute(*attr).is_some_and(|v| v.is_finite() && v > 0.0))))
            .expect("published ship with valid dogma").type_id;
        assert!(!db.query_one("SELECT EXISTS (SELECT 1 FROM game.corporations WHERE corporation_id=1 AND NOT deleted AND tax_rate > 0)", &[]).await.unwrap().get::<_, bool>("exists"), "fixture corporation must not collect bounty tax");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, address) = listener.accept().await.unwrap();
        let baseline_owners = baseline_progress_owners.clone();
        let (account, owner, system, ship) = db.transaction(|tx, _: &mut ()| {
            let baseline_owners = baseline_owners.clone();
            let keys = keys.clone();
            Box::pin(async move {
            let account = loop {
                let id: i64 = tx.query_one("SELECT nextval('game.accounts_user_id_seq') AS id", &[]).await?.get("id");
                if !baseline_owners.contains(&id) { break id; }
            };
            tx.execute("INSERT INTO game.accounts (user_id,user_name,password_hash,role) VALUES ($1,'drone-acceptance-' || gen_random_uuid()::text,$2,0)", &[&account, &&b"fixture"[..]]).await?;
            let owner = loop {
                let id: i64 = tx.query_one("SELECT nextval('game.characters_character_id_seq') AS id", &[]).await?.get("id");
                if !baseline_owners.contains(&id) { break id; }
            };
            tx.execute("INSERT INTO game.characters (character_id,user_id,name,race_id,bloodline_id,gender_id,corporation_id) VALUES ($1,$2,'drone-acceptance-' || gen_random_uuid()::text,1,1,1,1)", &[&owner, &account]).await?;
            let system = selected_system.unwrap_or(1_000_000_000_000_i64 + owner);
            tx.execute("UPDATE game.characters SET solar_system_id=$2, station_id=NULL, home_station_id=$3 WHERE character_id=$1", &[&owner, &system, &home]).await?;
            let ship = infinity_storage::dao::items::creation::positioned(tx, ship_type, owner, system, [0.0; 3]).await?;
            infinity_storage::dao::characters::selection::set_ship(tx, owner, ship).await?;
            if let Some(keys) = keys {
                #[cfg(feature = "tests-ships")]
                allocation_fence(tx, account).await?;
                keys.send((account, owner, ship)).expect("fixture key handoff receiver dropped");
            }
            Ok::<_, infinity_storage::Error>((account, owner, system, ship))
            })
        }, |result, ()| async move { Ok(result) }).await.unwrap();
        let world = World::new(db.clone(), sde.clone(), 1);
        let ball = Ball { id: ship, type_id: ship_type, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: Some(owner), signature_radius: None,
            mode: MODE_STOP, radius: 1.0, mass: 1e6, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0,
            pos: [0.0; 3], vel: [0.0; 3], old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None,
            goto: [0.0; 3], follow_id: 0, follow_range: 0.0, free: false, global: false, massive: false, interactive: false,
            warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0,
            cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() };
        world.add_ship(system, ball).await.unwrap();
        let fit = crate::services::fit::Fit::load(&db, sde.clone(), owner, ship).await.ok().expect("load pilot fit");
        let condition = crate::services::combat::prepare_condition_with_fit(&db, ship, &fit.dogma).await.ok().expect("load pilot condition");
        world.with(system, move |s| s.install_condition(ship, condition.into_condition(), fit)).await.expect("pilot system");
        crate::services::tests::fixture::bind_cold(&world, system, ship_type, &[(owner, ship)]).await;
        let cfg = Arc::new(Config::default());
        let login = Login { user_id: account, user_name: "drone-acceptance".into(), role: 0, client_id: owner, session_id: owner, language_id: "EN".into() };
        let mut client = Client::new(Conn::new(stream, address), cfg.clone(), db.clone(), sde.clone(), crate::chat::Hub::new(&cfg.chat.domain, db.clone(), world.clone()), world.clone(), login);
        client.session.apply(vec![("charid", Value::Int(owner)), ("corpid", Value::Int(1)), ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
        world.register_pilot(owner, client.notify_tx.clone());
        Self { db, sde, world, client, owner, account, #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-services"))] ship, system, _peer: peer, real_system, #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space"))] baseline_progress_owners }
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-effects"))]
    pub(in crate::services) async fn drone(&self, type_id: i32, count: i32, singleton: bool) -> i64 {
        self.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,$6) RETURNING item_id", &[&type_id, &self.owner, &self.ship, &FLAG_DRONE_BAY, &i64::from(count), &singleton]).await.unwrap().get("item_id")
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space"))]
    pub(in crate::services) async fn set(&self, item: i64, attr: i32, value: f64) {
        assert!(infinity_storage::dao::items::dogma::set_override(&self.db, item, attr, value).await.unwrap(), "override requires a real singleton item");
    }

    #[cfg(any(feature = "tests-combat", feature = "tests-social", feature = "tests-economy", feature = "tests-effects", feature = "tests-ships", feature = "tests-space", feature = "tests-slash", feature = "tests-services"))]
    pub(crate) async fn cleanup(self) {
        let owners: Vec<i64> = self.db.query("SELECT character_id FROM game.characters WHERE user_id=$1", &[&self.account]).await.unwrap().iter().map(|row| row.get("character_id")).collect();
        let fixtures: Vec<crate::services::tests::fixture::Fixture> = owners.iter().map(|&character| crate::services::tests::fixture::Fixture { account: self.account, character }).collect();
        let groups: Vec<i64> = self.db.query("SELECT group_id FROM game.repairable_recovery_groups WHERE beneficiary_id=ANY($1)", &[&owners]).await.unwrap().iter().map(|row| row.get("group_id")).collect();
        let members: Vec<(i64, i64)> = self.db.query("SELECT m.member_id, m.item_id FROM game.repairable_recovery_items m JOIN game.repairable_recovery_groups g ON g.group_id=m.group_id WHERE g.beneficiary_id=ANY($1)", &[&owners]).await.unwrap().iter().map(|row| (row.get("member_id"), row.get("item_id"))).collect();
        let member_ids: Vec<i64> = members.iter().map(|&(member, _)| member).collect();
        let recovery_items: Vec<i64> = members.iter().map(|&(_, item)| item).collect();
        let mut jobs: Vec<String> = members.iter().flat_map(|&(member, _)| ["repairable.payment.expiry", "repairable.delivery.arrival", "repairable.withdrawal.expiry"].iter().map(move |kind| format!("{kind}:{member}"))).collect();
        let fixture_rows = crate::services::tests::fixture::capture_fixture_rows(&self.db, &fixtures, &recovery_items).await.unwrap();
        let kills: Vec<i64> = self.db.query("SELECT kill_id FROM game.killmails WHERE victim_id=ANY($1)", &[&owners]).await.unwrap().iter().map(|r| r.get("kill_id")).collect();
        let messages: Vec<i64> = self.db.query("SELECT DISTINCT m.message_id FROM game.mail_messages m LEFT JOIN game.mail_status s ON s.message_id=m.message_id WHERE m.sender_id=ANY($1) OR s.char_id=ANY($1)", &[&owners]).await.unwrap().iter().map(|r| r.get("message_id")).collect();
        jobs.extend(kills.iter().map(|kill| format!("{}:{kill}", crate::services::bounty::payout::KIND)));
        let mut progress_owners = owners.clone();
        progress_owners.push(self.account);
        let mut progress_ids: Vec<String> = self.db.query("SELECT event_id::text AS id FROM game.progress_events WHERE subject_character_id=ANY($1) OR (kind='WalletChanged' AND (payload->'WalletChanged'->>'owner_id')::bigint=ANY($2)) OR (kind IN ('DamageApplied','RemoteRepairApplied','WarpScrambleApplied') AND (payload->kind->'target'->>'character_id')::bigint=ANY($1))", &[&owners, &progress_owners]).await.unwrap().iter().map(|row| row.get("id")).collect();
        for &owner in &owners { crate::services::tests::fixture::cleanup_recovery(&self.db, owner).await.unwrap(); }
        for &owner in &owners { crate::services::fleets::lifecycle::leave(&self.world, owner); }
        let fixture_owners = owners.clone();
        let all_balls = !self.real_system;
        let (ids, owned_drones): (Vec<i64>, Vec<(i64, String)>) = self.world.with(self.system, move |s| {
            let ids = s.balls().filter(|b| all_balls || fixture_owners.contains(&b.owner_id)).map(|b| b.id).collect();
            let drones = s.balls().filter_map(|b| {
                let drone = s.drone(b.id)?;
                if !fixture_owners.contains(&drone.owner()) { return None; }
                let entity = s.combat_entity(b.id)?;
                Some((entity.item_id, serde_json::to_string(&entity.incarnation).unwrap()))
            }).collect();
            (ids, drones)
        }).await.unwrap();
        for id in ids { self.world.remove_ball(self.system, id).await; crate::services::combat::forget_gm_spawn(&self.world, id); crate::services::combat::forget_ship(id); }
        crate::services::combat::reset(&self.client);
        for &owner in &owners { self.world.unobserve(owner); self.world.unregister_pilot_generation(owner, None); }
        self.world.flush_positions().await.unwrap();
        let mut owner_ids = owners.clone();
        owner_ids.push(self.account);
        let subject_ids = owners.clone();
        let drone_events: Vec<String> = self.db.transaction(|tx, _: &mut ()| {
            let owner_ids = owner_ids.clone();
            let subject_ids = subject_ids.clone();
            let owned_drones = owned_drones.clone();
            Box::pin(async move {
                let ids_all = crate::services::tests::fixture::cleanup_entity_progress(tx, &owned_drones).await?;
                crate::services::tests::fixture::cleanup_progress(tx, &owner_ids, &subject_ids).await?;
                Ok::<_, infinity_storage::Error>(ids_all)
            })
        }, |ids, ()| async move { Ok(ids) }).await.unwrap();
        progress_ids.extend(drone_events);
        if !self.real_system {
            self.db.execute("DELETE FROM game.map_events WHERE solar_system_id=$1", &[&self.system]).await.unwrap();
        }
        if self.real_system {
            self.db.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id=ANY($2)", &[&(infinity_storage::dao::map_telemetry::EventSource::Killmail as i16), &kills]).await.unwrap();
            for kill in &kills {
                let job = format!("{}:{kill}", crate::services::bounty::payout::KIND);
                self.db.execute("DELETE FROM game.jobs WHERE job_id=$1", &[&job]).await.unwrap();
                self.db.execute("DELETE FROM game.bounty_payouts WHERE killmail_id=$1", &[&kill]).await.unwrap();
            }
            self.db.execute("DELETE FROM game.mail_status WHERE message_id=ANY($1)", &[&messages]).await.unwrap();
            self.db.execute("DELETE FROM game.mail_messages WHERE message_id=ANY($1)", &[&messages]).await.unwrap();
            self.db.execute("DELETE FROM game.insurance WHERE owner_id=ANY($1)", &[&owners]).await.unwrap();
            self.db.execute("DELETE FROM game.killmails WHERE victim_id=ANY($1)", &[&owners]).await.unwrap();
        }
        for owner in owners {
            self.db.execute("DELETE FROM game.jobs WHERE job_id IN (SELECT 'kill-right-expiry:' || kill_right_id::text FROM game.kill_rights WHERE from_id=$1 OR to_id=$1)", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.kill_rights WHERE from_id=$1 OR to_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.notifications WHERE receiver_id=$1", &[&owner]).await.unwrap();
            infinity_storage::dao::jobs::cancel(&self.db, &format!("{}:{}", infinity_social::skills::completion::KIND, owner)).await.unwrap();
            self.db.execute("DELETE FROM game.skill_queue WHERE character_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.skills WHERE character_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.module_charges WHERE ship_id IN (SELECT item_id FROM game.items WHERE owner_id=$1)", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.weapon_banks WHERE ship_id IN (SELECT item_id FROM game.items WHERE owner_id=$1)", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.pending_reloads WHERE owner_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.item_attributes WHERE item_id IN (SELECT item_id FROM game.items WHERE owner_id=$1)", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.items WHERE owner_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.character_mining_ledger WHERE character_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.wallet_journal WHERE account_id IN (SELECT account_id FROM game.wallet_accounts WHERE owner_id=$1)", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.wallet_accounts WHERE owner_id=$1", &[&owner]).await.unwrap();
            self.db.execute("DELETE FROM game.characters WHERE character_id=$1 AND user_id=$2", &[&owner, &self.account]).await.unwrap();
        }
        self.db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&self.account]).await.unwrap();
        crate::services::tests::fixture::assert_fixture_removed(&self.db, &fixture_rows).await.unwrap();
        assert!(self.db.query("SELECT 1 FROM game.repairable_recovery_groups WHERE group_id=ANY($1)", &[&groups]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.repairable_recovery_items WHERE member_id=ANY($1)", &[&member_ids]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.jobs WHERE job_id=ANY($1)", &[&jobs]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.killmails WHERE kill_id=ANY($1)", &[&kills]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.map_events WHERE source=$1 AND source_id=ANY($2)", &[&(infinity_storage::dao::map_telemetry::EventSource::Killmail as i16), &kills]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.bounty_payouts WHERE killmail_id=ANY($1)", &[&kills]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.insurance WHERE owner_id=ANY($1)", &[&subject_ids]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.mail_messages WHERE message_id=ANY($1)", &[&messages]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.mail_status WHERE message_id=ANY($1)", &[&messages]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.progress_events WHERE event_id::text=ANY($1)", &[&progress_ids]).await.unwrap().is_empty());
        assert!(self.db.query("SELECT 1 FROM game.progress_deliveries WHERE event_id::text=ANY($1)", &[&progress_ids]).await.unwrap().is_empty());
    }
}
