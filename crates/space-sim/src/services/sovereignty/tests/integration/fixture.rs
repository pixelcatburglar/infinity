//! Real dedicated-database Hub fixture; all mutable rows are owned by recorded IDs.
use std::{collections::BTreeMap, sync::{Arc, Mutex}};
use infinity_core::{
    consts::{CATEGORY_MODULE, CATEGORY_SHIP, FLAG_CARGO, FLAG_HI_SLOT_FIRST, GROUP_SUN, KNOWN_SPACE_SYSTEM_START, ROLE_DIRECTOR, WORMHOLE_SYSTEM_START},
};
use {infinity_storage::dao::{items::space_ships::FreeShip, sovereignty::sources}, crate::{db::Db, services::{sovereignty::{recovery, Resources}}, space::World}}; use infinity_service::identity::Identity;
use infinity_sde::Sde;
#[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
#[path="../../../mercenary_dens/tests/mto/fixture.rs"]
mod tactical;

/// SDE dgmAttributeTypes: virusCoherence, used only to select real analyzer equipment.
const VIRUS_COHERENCE: i32 = 1909;
#[derive(Clone, Copy, Default,serde::Serialize,serde::Deserialize)]
pub(super) struct Ids {
    pub account: i64,
    pub characters: [i64; 3],
    pub corps: [i64; 3],
    pub alliances: [i64; 2],
    pub systems: [i64; 2],
    pub ships: [i64; 3],
    pub modules: [i64; 3],
    #[serde(default)]
    pub analyzers: [i64; 2],
    pub cloak: i64,
    pub assistance: i64,
    pub fuel: [i64; 3],
    pub station: i64,
    pub gate: i64,
    pub destination_gate: i64,
    pub destination_system: i64,
    pub sources: [i64; 2],
    pub development_present: [bool; 2],
    #[serde(default)]
    pub network_systems: [i64; 32],
    #[serde(default)]
    pub network_development_present: [bool; 32],
}

#[derive(Default)]
pub(super) struct Recorded { pub ids: Ids, pub world: Option<Arc<World>>, pub access_groups:Vec<i64> }

pub(super) struct Fixture {
    pub resources: Resources, pub ids: Ids, pilot_systems: Mutex<[i64; 3]>,
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    recorded: Arc<Mutex<Recorded>>,
}

impl Fixture {
    pub async fn new(recorded: Arc<Mutex<Recorded>>) -> Self {
        Self::build(recorded,false,0,false,false,false).await
    }

    pub async fn new_native(recorded: Arc<Mutex<Recorded>>) -> Self {
        Self::build(recorded,true,0,false,false,false).await
    }
    #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
    pub async fn new_recon(recorded: Arc<Mutex<Recorded>>) -> Self {
        Self::build(recorded,true,0,false,true,false).await
    }
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    pub async fn new_skyhooks(recorded:Arc<Mutex<Recorded>>)->Self {
        Self::build(recorded,false,infinity_core::consts::GM_ROLES,false,false,false).await
    }
    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    pub async fn new_workforce(recorded:Arc<Mutex<Recorded>>)->Self {
        Self::build(recorded,false,infinity_core::consts::GM_ROLES,true,false,false).await
    }

    async fn start_world(db: &Db, sde: &Arc<Sde>, recorded: &Arc<Mutex<Recorded>>) -> Arc<World> {
        let world = World::new(db.clone(), sde.clone(), 16);
        recorded.lock().unwrap().world = Some(world.clone());
        let chat = crate::chat::Hub::new("test", db.clone(), world.clone());
        let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).expect("Hub integration content configuration");
        config.lua.enabled = true;
        config.lua.call_budget_ms = config.lua.call_budget_ms.max(10_000);
        crate::lua::initialize_content(&config.lua, db, sde).await.unwrap();
        crate::lua::start(&config, db, sde, &world, &chat).await.unwrap();
        world
    }

    #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
    pub(super) async fn resume(ids: Ids, recorded: Arc<Mutex<Recorded>>) -> Self {
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = Arc::new(crate::sde::load(&db).await.unwrap());
        recorded.lock().unwrap().ids = ids;
        let world = Self::start_world(&db, &sde, &recorded).await;
        let resources = Resources { db, sde, world };
        recovery::recover(&resources).await.unwrap();
        crate::services::skyhooks::recovery::restore(&resources.db, &resources.sde, &resources.world).await.unwrap();
        crate::services::mercenary_dens::recovery::recover_all(&resources.db, &resources.sde, &resources.world).await.unwrap();
        crate::space::sovereignty::open(&resources.world);
        let fixture = Self { resources, ids, pilot_systems: Mutex::new([0; 3]), recorded };
        for index in 0..ids.characters.len() {
            let current = infinity_storage::dao::characters::ship::current(&fixture.resources.db, ids.characters[index]).await.unwrap().unwrap();
            assert!(current.station.is_none());
            let ship = current.ship.unwrap();
            let row = fixture.resources.db.query_one("SELECT x,y,z FROM game.items WHERE item_id=$1", &[&ship]).await.unwrap();
            let position = [row.get::<_,Option<f64>>("x").unwrap(),row.get::<_,Option<f64>>("y").unwrap(),row.get::<_,Option<f64>>("z").unwrap()];
            fixture.admit_pilot(index, ship, current.system.unwrap(), position).await;
        }
        fixture
    }

    async fn build(recorded: Arc<Mutex<Recorded>>, native_budget: bool, role:i64, workforce:bool, recon:bool, tactical:bool) -> Self {
        let began = std::time::Instant::now();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        // Recovery intentionally visits all sovereignty rows, so refuse a shared domain.
        let empty: bool = db.query_one("SELECT NOT EXISTS (SELECT 1 FROM game.sov_systems) AND NOT EXISTS (SELECT 1 FROM game.sov_structures) AND NOT EXISTS (SELECT 1 FROM game.sov_capture_targets) AND NOT EXISTS (SELECT 1 FROM game.sov_link_sources) AND NOT EXISTS (SELECT 1 FROM game.sov_link_source_changes) AND NOT EXISTS (SELECT 1 FROM game.sov_alliance_policy) AND NOT EXISTS (SELECT 1 FROM game.sov_history) AS empty", &[]).await.unwrap().get("empty");
        assert!(empty, "integration recovery requires an empty dedicated sovereignty domain");
        let sde = Arc::new(crate::sde::load(&db).await.unwrap());
        if tactical {eprintln!("MTO fixture phase=sde-loaded elapsed={:?}",began.elapsed());}
        let systems: Vec<_> = sde.map.systems().filter(|s| {
            (KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&s.solar_system_id)
                && s.faction_id.is_none() && s.security.is_some_and(|v| v.is_finite() && v <= 0.0 && v <= sde.sovereignty.hub().deploy.max_security_level)
                && s.constellation_id.is_some() && s.region_id.is_some()
                && sde.map.celestials(s.solar_system_id).filter(|c| c.group_id == Some(i64::from(GROUP_SUN)) && c.x.is_some() && c.y.is_some() && c.z.is_some()).count() == 1
        }).map(|s| s.solar_system_id).collect();
        let (system1, station) = systems.iter().find_map(|&system| {
            let station = sde.map.stations().find(|station| station.solar_system_id == Some(system)
                && station.owner_id.is_some() && station.type_id.is_some()
                && [station.x, station.y, station.z].iter().all(|v| v.is_some_and(f64::is_finite))
                && sde.map.celestial(station.station_id).is_some_and(|c| c.solar_system_id == Some(system) && c.type_id.is_some()
                    && [c.x, c.y, c.z].iter().all(|v| v.is_some_and(f64::is_finite))))?;
            Some((system, station.station_id))
        }).expect("eligible null-security system with an NPC station");
        let (system0, gate, destination_gate, destination_system) = systems.iter().filter(|&&system| system != system1).find_map(|&system| {
            if role!=0 || recon {
                let reagent=sde.sov_resources.planets.iter().find(|planet|!planet.reagents.is_empty()
                    && sde.map.celestial(planet.planet).is_some_and(|body|body.solar_system_id==Some(system)))?;
                if !sde.sov_resources.planets.iter().any(|planet|planet.planet!=reagent.planet && (planet.power>0 || planet.workforce>0)
                    && sde.map.celestial(planet.planet).is_some_and(|body|body.solar_system_id==Some(system))) {return None;}
            }
            let gate = sde.map.celestials(system).filter(|c| c.type_id.is_some() && [c.x, c.y, c.z].iter().all(|v| v.is_some_and(f64::is_finite)))
                .filter_map(|c| sde.map.stargate(c.item_id))
                .find(|gate| gate.solar_system_id == Some(system)
                    && gate.dest_solar_system_id.is_some_and(|id| id != system && sde.map.system(id).is_some())
                    && gate.dest_stargate_id.is_some_and(|id| sde.map.stargate(id).is_some()
                        && sde.map.celestial(id).is_some_and(|c| c.solar_system_id == gate.dest_solar_system_id
                            && c.type_id.is_some() && [c.x, c.y, c.z].iter().all(|v| v.is_some_and(f64::is_finite)))))?;
            Some((system, gate.stargate_id, gate.dest_stargate_id?, gate.dest_solar_system_id?))
        }).expect("distinct eligible null-security system with a connected stargate");
        let systems = [system0, system1];
        let candidates = if tactical {Vec::new()}else{entosis_candidates(&sde)};
        let mut candidates=candidates;
        if recon {
            candidates.retain(|candidate| sde.types.attribute(candidate.ship, infinity_core::consts::dogma::ATTR_MED_SLOTS).is_some_and(|slots| slots >= 3.0));
        }
        if role!=0 && !tactical {
            let silo=sde.space_components.silo(infinity_sde::space_components::skyhooks::TYPE_REAGENT_SILO).expect("reagent silo component");
            candidates.retain(|candidate|sde.types.get(candidate.ship).is_some_and(|ty|
                sde.typelists.contains(silo.ship_type_list,ty.type_id,ty.group_id,ty.category_id)));
        }
        let initial = if tactical {None}else{Some(candidates.iter().find(|c| !c.capital).expect("a real initial noncapital Entosis candidate"))};
        let ship_type = if let Some(initial)=initial {initial.ship}else{
            #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
            {crate::services::tests::fixture::combat::named(&sde,"Caracal Navy Issue")}
            #[cfg(not(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services")))]
            {unreachable!("tactical fixture requires its selected test domains")}
        };
        let starter=initial.map(|candidate|(candidate.module,candidate.fuel,candidate.quantity));
        let cloaks = if tactical {Vec::new()}else{cloak_candidates(&sde)};
        let initial_cloak = if tactical {None}else{Some(*cloaks.first().expect("SDE high-slot cloak module"))};
        let assistance = if tactical {Vec::new()}else{assistance_candidates(&sde)};
        let initial_assistance = if tactical {None}else{Some(*assistance.first().expect("SDE remote assistance module"))};
        let cloak: i64 = db.query_one("SELECT nextval('game.items_item_id_seq') AS cloak", &[]).await.unwrap().get("cloak");
        let assistance_id: i64 = db.query_one("SELECT nextval('game.items_item_id_seq') AS assistance", &[]).await.unwrap().get("assistance");
        let row = db.query_one("SELECT nextval('game.characters_character_id_seq') AS c0, nextval('game.characters_character_id_seq') AS c1, nextval('game.characters_character_id_seq') AS c2, nextval('game.corporations_corporation_id_seq') AS p0, nextval('game.corporations_corporation_id_seq') AS p1, nextval('game.corporations_corporation_id_seq') AS p2, nextval('game.alliances_alliance_id_seq') AS a0, nextval('game.alliances_alliance_id_seq') AS a1, nextval('game.items_item_id_seq') AS s0, nextval('game.items_item_id_seq') AS s1, nextval('game.items_item_id_seq') AS s2, nextval('game.items_item_id_seq') AS h0, nextval('game.items_item_id_seq') AS h1, nextval('game.items_item_id_seq') AS m0, nextval('game.items_item_id_seq') AS m1, nextval('game.items_item_id_seq') AS m2, nextval('game.items_item_id_seq') AS f0, nextval('game.items_item_id_seq') AS f1, nextval('game.items_item_id_seq') AS f2", &[]).await.unwrap();
        let mut development_present = [false; 2];
        for (index, system) in systems.iter().enumerate() {
            development_present[index] = crate::dao::sovereignty::development::read(&db,*system).await.unwrap().is_some();
        }
        #[cfg(all(feature="tests-content",feature="tests-gateway"))]
        let (network_systems,network_development_present)={
            let mut systems=[0;32];let mut development=[false;32];
            if workforce {
                for (index,system) in super::workforce_flow::scene::topology(&sde).into_iter().enumerate() {
                    systems[index]=system;
                    development[index]=crate::dao::sovereignty::development::read(&db,system).await.unwrap().is_some();
                }
            }
            (systems,development)
        };
        #[cfg(not(all(feature="tests-content",feature="tests-gateway")))]
        let (network_systems,network_development_present)={let _=workforce;([0;32],[false;32])};
        let mut ids = Ids { account: 0, characters: [row.get("c0"), row.get("c1"), row.get("c2")], corps: [row.get("p0"), row.get("p1"), row.get("p2")], alliances: [row.get("a0"), row.get("a1")], systems, ships: [row.get("s0"), row.get("s1"), row.get("s2")], sources: [row.get("h0"), row.get("h1")], modules: [row.get("m0"), row.get("m1"), row.get("m2")], analyzers: [0; 2], fuel: [row.get("f0"), row.get("f1"), row.get("f2")], cloak, assistance: assistance_id, station, gate, destination_gate, destination_system, development_present, network_systems, network_development_present };
        if recon {
            let row=db.query_one("SELECT nextval('game.items_item_id_seq') AS data, nextval('game.items_item_id_seq') AS relic",&[]).await.unwrap();
            ids.analyzers=[row.get("data"),row.get("relic")];
        }
        let hub_type = sde.sovereignty.hub().type_id;
        let positions = [star_position(&sde, ids.systems[0]), star_position(&sde, ids.systems[1])];
        let locations = ids.systems.map(|id| {
            let system = sde.map.system(id).unwrap();
            (system.constellation_id, system.region_id)
        });
        ids=db.transaction(|tx, _: &mut ()| {
            let recorded=recorded.clone();
            #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
            let sde=sde.clone();
            Box::pin(async move {
            let mut ids=ids;
            ids.account=infinity_storage::dao::accounts::authentication::register(tx,&format!("hub-fixture-{}",ids.characters[0]),b"fixture",role,0).await?.user_id;
            recorded.lock().unwrap().ids=ids;
            if (role!=0 || recon) && !tactical {record_identity(tx,&ids).await?;}
            for i in 0..3 {
                let system_index = usize::from(i == 1);
                tx.execute("INSERT INTO game.characters (character_id,user_id,name,race_id,bloodline_id,gender_id,corporation_id,corp_roles,ship_id,station_id,solar_system_id,constellation_id,region_id) VALUES ($1,$2,'hub-pilot-' || $1::bigint::text,1,1,1,$3,$4,$5,NULL,$6,$7,$8)", &[&ids.characters[i], &ids.account, &ids.corps[i], &ROLE_DIRECTOR, &ids.ships[i], &ids.systems[system_index], &locations[system_index].0, &locations[system_index].1]).await?;
                tx.execute("INSERT INTO game.corporations (corporation_id,name,ticker,ceo_id,creator_id,station_id,created,alliance_id,alliance_joined) VALUES ($1,'hub-corp-' || $1::bigint::text,'H' || $1::bigint::text,$2,$2,1,1,$3,1)", &[&ids.corps[i], &ids.characters[i], &ids.alliances[usize::from(i == 2)]]).await?;
                let p = positions[system_index];
                tx.execute("INSERT INTO game.items (item_id,type_id,owner_id,location_id,flag_id,quantity,singleton,x,y,z) VALUES ($1,$2,$3,$4,0,1,true,$5,$6,$7)", &[&ids.ships[i], &ship_type, &ids.characters[i], &ids.systems[system_index], &p[0], &p[1], &p[2]]).await?;
                if let Some((module_type,fuel_type,fuel_quantity))=starter {
                    tx.execute("INSERT INTO game.items (item_id,type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,$5,1,true,true)", &[&ids.modules[i], &module_type, &ids.characters[i], &ids.ships[i], &FLAG_HI_SLOT_FIRST]).await?;
                    tx.execute("INSERT INTO game.items (item_id,type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,$6,false)", &[&ids.fuel[i], &fuel_type, &ids.characters[i], &ids.ships[i], &FLAG_CARGO, &i64::from(fuel_quantity)]).await?;
                }
                sources::ensure(tx, ids.characters[i]).await?;
            }
            infinity_storage::dao::items::ship_assembly::begin_new(tx, &ids.ships).await?;
            if let (Some(initial_cloak),Some((initial_assistance,initial_assistance_flag)))=(initial_cloak,initial_assistance) {
                tx.execute("INSERT INTO game.items (item_id,type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,$5,1,true,true)", &[&ids.cloak, &initial_cloak, &ids.characters[0], &ids.ships[0], &(FLAG_HI_SLOT_FIRST + 1)]).await?;
                tx.execute("INSERT INTO game.items (item_id,type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,$5,1,true,true)", &[&ids.assistance, &initial_assistance, &ids.characters[0], &ids.ships[0], &initial_assistance_flag]).await?;
            }
            for i in 0..2 {
                let corp = ids.corps[if i == 0 { 0 } else { 2 }];
                let character = ids.characters[if i == 0 { 0 } else { 2 }];
                tx.execute("INSERT INTO game.alliances (alliance_id,name,short_name,executor_corp_id,creator_corp_id,creator_char_id,created) VALUES ($1,'hub-alliance-' || $1::bigint::text,'H' || $1::bigint::text,$2,$2,$3,$4)", &[&ids.alliances[i], &corp, &character, &infinity_core::time::filetime_now()]).await?;
                if !tactical {
                    let quantity: i64 = if i == 0 { 1 } else { 2 };
                    tx.execute("INSERT INTO game.items (item_id,type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,$6,false)", &[&ids.sources[i], &hub_type, &ids.characters[i], &ids.ships[i], &FLAG_CARGO, &quantity]).await?;
                }
            }
            #[cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
            if tactical {
                ids.sources=[0;2];ids.modules=[0;3];ids.fuel=[0;3];ids.cloak=0;ids.assistance=0;
                let grade=infinity_storage::dao::accounts::subscriptions::by_user(tx,ids.account).await?;
                assert!(infinity_storage::dao::accounts::subscriptions::set_grade(tx,ids.account,infinity_service::subscriptions::OMEGA,None,None,grade.revision).await?);
                for index in 0..2 {
                    let fit=super::mercenary_den_economy::mto::loadout::fit(tx,&sde,ids.characters[index],ids.ships[index]).await
                        .map_err(|error|infinity_storage::Error::Progress(anyhow::anyhow!("{error:?}")))?;
                    ids.modules[index]=fit.weapons[0].0;
                }
                recorded.lock().unwrap().ids=ids;
                record_identity(tx,&ids).await?;
            }
            Ok::<_, infinity_storage::Error>(ids)
        })}, |ids, ()| async move { Ok(ids) }).await.unwrap();
        if recon {
            for (index, skill) in [infinity_core::consts::SKILL_HACKING, infinity_core::consts::SKILL_ARCHAEOLOGY].into_iter().enumerate() {
                let ty = analyzer_candidates(&sde,skill).into_iter().next().expect("published analyzer with doHacking and a medium rack");
                db.execute("INSERT INTO game.items(item_id,type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES($1,$2,$3,$4,$5,1,true,true)",
                    &[&ids.analyzers[index],&ty,&ids.characters[0],&ids.ships[0],&(infinity_core::consts::FLAG_MED_SLOT_FIRST+1+index as i32)]).await.unwrap();
            }
        }
        let baseline=if tactical {None}else{
            let (module_type, baseline_duration) = provision_candidate(&db, &sde, ids, 0, &candidates, &cloaks, &assistance, None, false, None).await;
            let (_, capital_duration) = provision_candidate(&db, &sde, ids, 2, &candidates, &cloaks, &assistance, Some((module_type, baseline_duration)), false, None).await;
            let (_, baseline_duration) = provision_candidate(&db, &sde, ids, 0, &candidates, &cloaks, &assistance, Some((module_type, baseline_duration)), !recon, None).await;
            if !recon { assert!(capital_duration > baseline_duration, "capital Entosis duration must exceed the final subcapital fit"); }
            provision_candidate(&db, &sde, ids, 1, &candidates, &cloaks, &assistance, Some((module_type, baseline_duration)), false, None).await;
            Some((module_type,baseline_duration))
        };
        if tactical {eprintln!("MTO fixture phase=identity-fit-committed elapsed={:?}",began.elapsed());}
        let world = Self::start_world(&db, &sde, &recorded).await;
        // The host has compiled the sole policy, but no system actor or gameplay exists yet.
        if native_budget {
            let (module_type,baseline_duration)=baseline.expect("native fixture has a real Entosis baseline");
            let policy = crate::lua::content_policy(crate::lua::content::indices::NAMESPACE).unwrap();
            let adm_bound = policy.indices().expect("compiled development policy").occupancy.max;
            let node_seconds = sde.sovereignty.command_node().expect("command-node component").capture.capture_time_seconds * adm_bound * if recon { 16.0 } else { 1.0 };
            let hub_seconds = sde.sovereignty.hub().capture.capture_time_seconds * 2.0;
            let (_, native_duration) = provision_candidate(&db, &sde, ids, 0, &candidates, &cloaks, &assistance, Some((module_type, baseline_duration)), !recon, Some(node_seconds + if recon { hub_seconds * 3.0 } else { 0.0 })).await;
            let (_, native_capital_duration) = provision_candidate(&db, &sde, ids, 2, &candidates, &cloaks, &assistance, Some((module_type, native_duration)), false, Some(if recon { node_seconds + hub_seconds * 2.0 } else { hub_seconds })).await;
            if recon {
                provision_candidate(&db,&sde,ids,1,&candidates,&cloaks,&assistance,Some((module_type,native_duration)),false,Some(hub_seconds*2.0)).await;
            }
            if !recon { assert!(native_capital_duration > native_duration, "native capital fit must retain its real duration modifier"); }
        }
        let resources = Resources { db, sde, world };
        recovery::recover(&resources).await.unwrap();
        crate::space::sovereignty::open(&resources.world);
        let fixture = Self {
            resources, ids, pilot_systems: Mutex::new([ids.systems[0], ids.systems[1], ids.systems[0]]),
            #[cfg(all(feature="tests-content",feature="tests-gateway"))]
            recorded,
        };
        if !tactical {
            for (pilot, system) in [(0, 0), (1, 1), (2, 0)] {
                fixture.install_pilot(pilot, system, positions[system]).await;
            }
        }
        if tactical {eprintln!("MTO fixture phase=content-ready-before-pilot-admission elapsed={:?}",began.elapsed());}
        fixture
    }

    #[cfg(all(feature="tests-content",feature="tests-gateway"))]
    /// Own the recording context before entering an HRTB transaction closure.
    /// The sidecar records a creation attempt, never a commit-success claim.
    pub(super) fn access_group_recorder(&self)->impl Fn(i64)->Result<(),infinity_storage::Error>+Clone+Send+Sync+'static {
        let recorded=self.recorded.clone();let ids=self.ids;
        move |group| {
            use std::io::Write;
            let persist=||->anyhow::Result<()> {
                anyhow::ensure!(group>0,"invalid access-group identity");
                let path=std::path::PathBuf::from(std::env::var_os("INFINITY_SKYHOOK_FIXTURE_EVIDENCE").ok_or_else(||anyhow::anyhow!("missing skyhook fixture identity evidence"))?);
                let identity:serde_json::Value=serde_json::from_slice(&std::fs::read(&path)?)?;
                anyhow::ensure!(identity.get("ids")==Some(&serde_json::to_value(ids)?),"ACL evidence belongs to another fixture");
                let bytes=serde_json::to_vec_pretty(&serde_json::json!({"stage":"before_access_group_creation_commit","group_id":group,"fixture":identity}))?;
                let sidecar=path.with_extension(format!("access-group-{group}.json"));
                let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(sidecar)?;
                file.write_all(&bytes)?;file.sync_all()?;
                Ok(())
            };
            persist().map_err(infinity_storage::Error::Progress)?;
            recorded.lock().unwrap().access_groups.push(group);
            Ok(())
        }
    }

    pub fn identity(&self, index: usize) -> Identity {
        Identity { char_id: self.ids.characters[index], ship_id: Some(self.ids.ships[index]), corp_id: self.ids.corps[index], station_id: None, system_id: Some(self.pilot_systems.lock().unwrap()[index]) }
    }

    pub async fn install_pilot(&self, index: usize, system_index: usize, position: [f64; 3]) {
        self.install_pilot_in_system(index, self.ids.systems[system_index], position).await;
    }

    pub async fn install_pilot_in_system(&self, index: usize, system: i64, position: [f64; 3]) {
        let ids = self.ids;
        let map = self.resources.sde.map.system(system).unwrap();
        let old = self.pilot_systems.lock().unwrap()[index];
        self.resources.world.remove_ball(old, ids.ships[index]).await;
        position_pilot(&self.resources.db,ids,index,system,(map.constellation_id,map.region_id),position).await.unwrap();
        self.admit_pilot(index, ids.ships[index], system, position).await;
    }

    async fn admit_pilot(&self, index: usize, ship: i64, system: i64, position: [f64; 3]) {
        let ids = self.ids;
        let ty: i32 = self.resources.db.query_one("SELECT type_id FROM game.items WHERE item_id=$1", &[&ship]).await.unwrap().get("type_id");
        let row = FreeShip { item_id: ship, type_id: ty, owner_id: ids.characters[index], corporation_id: ids.corps[index], alliance_id: ids.alliances[usize::from(index == 2)], pos: position };
        self.resources.world.system(system).await.unwrap();
        let cold = crate::services::crimewatch::law::LawCold::acquire(&self.resources.world).await;
        let mut prepared = crate::services::ship::balls::piloted(&self.resources.db, self.resources.sde.clone(), &row, ids.characters[index], 0.0).await.unwrap();
        crate::services::ship::balls::bind_law(&mut prepared, &self.resources.world, &cold).await.unwrap();
        self.resources.world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        drop(cold);
        self.pilot_systems.lock().unwrap()[index] = system;
    }
}

async fn position_pilot(ex:&(impl infinity_storage::Executor+?Sized),ids:Ids,index:usize,system:i64,
    map:(Option<i64>,Option<i64>),position:[f64;3])->Result<(),infinity_storage::Error> {
    ex.execute("UPDATE game.characters SET solar_system_id=$2,constellation_id=$3,region_id=$4,station_id=NULL,ship_id=$5 WHERE character_id=$1",&[&ids.characters[index],&system,&map.0,&map.1,&ids.ships[index]]).await?;
    ex.execute("UPDATE game.items SET location_id=$2,x=$3,y=$4,z=$5 WHERE item_id=$1 AND owner_id=$6",&[&ids.ships[index],&system,&position[0],&position[1],&position[2],&ids.characters[index]]).await?;
    Ok(())
}

/// Sixteen paid cycles allow lifecycle scenarios to exercise repeated links.
const FIXTURE_FUEL_CYCLES: i32 = 16;

/// Full paid warmup, complete target capture and the terminal cycle, using fitted values.
pub(super) fn paid_capture_budget(capture_seconds: f64, duration_ms: f64, units: i64) -> (i64, i64) {
    assert!(capture_seconds.is_finite() && capture_seconds > 0.0 && duration_ms.is_finite() && duration_ms > 0.0 && units > 0);
    let repeat = (capture_seconds / infinity_core::time::ms_to_seconds(duration_ms)).ceil() as i64 + 2;
    (repeat, units.checked_mul(repeat).expect("fixture paid capture budget overflow"))
}

/// Real analyzer equipment only; hull restrictions are evaluated by the ordinary
/// loaded-fit validator for every candidate hull, not copied from dogma policy.
fn analyzer_candidates(sde:&Sde,skill:i32)->Vec<i32> {
    use infinity_core::consts::dogma::{EFFECT_HACKING,EFFECT_MED_POWER};
    let mut types:Vec<_>=sde.types.iter().filter(|ty|ty.published==Some(true) && ty.category_id==Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|effect|effect.effect_id==EFFECT_HACKING)
        && ty.effects().iter().any(|effect|effect.effect_id==EFFECT_MED_POWER)
        && matches!(crate::services::hacking::required_analyzer_skill(ty),Ok(Some(required)) if required==skill))
        .map(|ty|ty.type_id).collect();
    types.sort_by(|a,b|sde.types.attribute(*b,VIRUS_COHERENCE).unwrap_or(0.0)
        .total_cmp(&sde.types.attribute(*a,VIRUS_COHERENCE).unwrap_or(0.0)).then(a.cmp(b)));
    types
}
async fn provision_candidate(db: &Db, sde: &Arc<Sde>, ids: Ids, index: usize, candidates: &[Candidate], cloaks: &[i32], assistance: &[(i32, i32)], reference: Option<(i32, f64)>, check_projection: bool, capture_seconds: Option<f64>) -> (i32, f64) {
    use infinity_core::consts::dogma::*;
    use crate::services::{effects::{fitting, registry::{self, EffectAttribute}}, fit::{Fit}};
    use infinity_dogma::Key;
    let effect = registry::resolve(sde, EFFECT_ENTOSIS_LINK).unwrap();
    let capital = index == 2 && ids.analyzers[0] == 0;
    let can_cloak = sde.dogma.attributes_by_name("canCloak").next().expect("SDE canCloak attribute").attribute_id;
    let disallow_cloaking = sde.dogma.attributes_by_name("disallowCloaking").next().expect("SDE disallowCloaking attribute").attribute_id;
    let early_deactivation = sde.dogma.attributes_by_name("disallowEarlyDeactivation").next().expect("SDE disallowEarlyDeactivation attribute").attribute_id;
    let mut rejections = BTreeMap::<String, (usize, String)>::new();
    let mut eligible = 0_usize;
    let analyzer_pairs:Vec<_>=if index==0 && ids.analyzers[0]!=0 {
        let data=analyzer_candidates(sde,infinity_core::consts::SKILL_HACKING);
        let relic=analyzer_candidates(sde,infinity_core::consts::SKILL_ARCHAEOLOGY);
        data.into_iter().flat_map(|data|relic.iter().map(move |&relic|Some([data,relic]))).collect()
    }else{vec![None]};
    for candidate in candidates.iter().filter(|candidate| candidate.capital == capital
        && candidate.hub_room >= candidate.hub_volume * match index { 0 => 1.0, 1 => 2.0, _ => 0.0 }
        && (!capital || candidate.duration_modifier)
        && reference.is_none_or(|(module, _)| candidate.module == module)
        && (index != 0 || candidates.iter().any(|other| other.capital && other.duration_modifier && other.module == candidate.module))) {
        eligible += 1;
        let (ship_type, module_type, fuel_type, quantity) = (candidate.ship, candidate.module, candidate.fuel, candidate.quantity);
        let options: Vec<Option<i32>> = if index == 0 { cloaks.iter().copied().map(Some).collect() } else { vec![None] };
        for cloak in options {
        let repairs: Vec<Option<(i32, i32)>> = if index == 0 { assistance.iter().copied().map(Some).collect() } else { vec![None] };
        for repair in repairs {
        'candidate_fit: for &analyzer_types in &analyzer_pairs {
        macro_rules! reject {
            ($reason:expr) => {{
                let reason = $reason;
                let entry = rejections.entry(reason).or_insert_with(|| (0, format!("ship={} module={} cloak={cloak:?} assistance={repair:?} analyzers={analyzer_types:?}", candidate.ship, candidate.module)));
                entry.0 += 1;
                continue 'candidate_fit;
            }};
        }
        let mut types = vec![ship_type, module_type];
        types.extend(cloak);
        types.extend(repair.map(|(ty, _)| ty));
        if let Some(analyzers)=analyzer_types { types.extend(analyzers); }
        let Some(skills) = crate::services::tests::fixture::skills::fixture_skills(sde, &types) else { reject!("invalid SDE skill prerequisites".to_string()) };
        let analyzer_skills = [infinity_core::consts::SKILL_HACKING,infinity_core::consts::SKILL_ARCHAEOLOGY]
            .map(|skill| (skill,infinity_social::skills::formulas::sp_for_level(infinity_social::skills::training::skill_type(sde,skill).rank,5)));
        db.transaction(|tx, _: &mut ()| {
            let skills = skills.clone();
            Box::pin(async move {
                let existing = infinity_storage::dao::skills::levels::levels(tx, ids.characters[index]).await?;
                let skill_ids: Vec<_> = existing.iter().map(|row| row.type_id).collect();
                infinity_storage::dao::skills::training::remove(tx, ids.characters[index], &skill_ids).await?;
                for (skill, level, points) in skills {
                    infinity_storage::dao::skills::training::starting_skill(tx, ids.characters[index], skill, level, points).await?;
                }
                if index == 0 && ids.analyzers[0] != 0 {
                    for (skill,points) in analyzer_skills {
                        infinity_storage::dao::skills::training::set_level(tx,ids.characters[index],skill,5,points).await?;
                    }
                }
                if let Some(analyzers)=analyzer_types {
                    for (item,type_id) in ids.analyzers.into_iter().zip(analyzers) {
                        tx.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1 AND owner_id=$3",&[&item,&type_id,&ids.characters[0]]).await?;
                    }
                }
                tx.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1 AND owner_id=$3", &[&ids.ships[index], &ship_type, &ids.characters[index]]).await?;
                tx.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1 AND owner_id=$3", &[&ids.modules[index], &module_type, &ids.characters[index]]).await?;
                tx.execute("UPDATE game.items SET type_id=$2,quantity=$3 WHERE item_id=$1 AND owner_id=$4", &[&ids.fuel[index], &fuel_type, &i64::from(quantity), &ids.characters[index]]).await?;
                if let Some(cloak) = cloak {
                    tx.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1 AND owner_id=$3", &[&ids.cloak, &cloak, &ids.characters[index]]).await?;
                }
                if let Some((repair, flag)) = repair {
                    tx.execute("UPDATE game.items SET type_id=$2,flag_id=$3 WHERE item_id=$1 AND owner_id=$4", &[&ids.assistance, &repair, &flag, &ids.characters[index]]).await?;
                }
                Ok::<_, infinity_storage::Error>(())
            })
        }, |(), ()| async move { Ok(()) }).await.unwrap();
        let mut fit = Fit::load(db, sde.clone(), ids.characters[index], ids.ships[index]).await.expect("load Entosis fit");
        let modules = infinity_storage::dao::items::fit::modules(db, ids.ships[index]).await.expect("load Entosis modules");
        for (label, item) in [("Entosis", Some(ids.modules[index])), ("cloak", cloak.map(|_| ids.cloak)), ("assistance", repair.map(|_| ids.assistance))] {
            let Some(item) = item else { continue };
            let was_online = fit.dogma.module_state(item).is_some_and(|state| state.0);
            for (stage, result) in [
                ("fit", fitting::validate_fit_loaded(&fit, sde, &modules, item)),
                ("online", fitting::validate_online_loaded(&mut fit, sde, &modules, item)),
            ] {
                if let Err(error) = result {
                    match error {
                        infinity_service::call::CallError::Internal(error) => panic!("{label} {stage} validation failed internally: {error:#}"),
                        error => reject!(format!("{label} {stage}: {error:?}")),
                    }
                }
            }
            fit.dogma.set_module_online(item, was_online);
        }
        if index == 0 {
            for analyzer in ids.analyzers.into_iter().filter(|id| *id != 0) {
                if let Err(error) = fitting::validate_fit_loaded(&fit,sde,&modules,analyzer) { reject!(format!("analyzer {analyzer} types={analyzer_types:?} fit: {error:?}")); }
                if let Err(error) = fitting::validate_online_loaded(&mut fit,sde,&modules,analyzer) { reject!(format!("analyzer {analyzer} types={analyzer_types:?} online: {error:?}")); }
            }
        }
        if skills.iter().any(|&(skill, level, _)| fit.dogma.value(Key::Skill(skill), ATTR_SKILL_LEVEL) < f64::from(level)) { reject!("effective skill level below staged requirement".to_string()); }
        if let Some((ty, _)) = repair {
            use crate::services::effects::{EffectKind, registry::EffectFlag};
            let usable = sde.types.get(ty).unwrap().effects().iter().filter_map(|row| registry::resolve(sde, row.effect_id))
                .filter(|effect| matches!(effect.kind, EffectKind::Projected { .. }) && effect.has(EffectFlag::Assistance))
                .any(|effect| effect.attribute(EffectAttribute::Duration).is_some_and(|id| {
                    let v = fit.dogma.value(Key::Module(ids.assistance), id);
                    v.is_finite() && v > 0.0
                }) && effect.attribute(EffectAttribute::Range).is_some_and(|id| {
                    let v = fit.dogma.value(Key::Module(ids.assistance), id); v.is_finite() && v > 0.0
                }));
            if !usable { reject!("assistance has no usable projected effect".to_string()); }
            if check_projection && !projection_changes_capital(db, sde, ids, ty, &fit).await { reject!("assistance does not change capital target attributes".to_string()); }
        }
        let module = Key::Module(ids.modules[index]);
        let duration = fit.dogma.value(module, effect.attribute(EffectAttribute::Duration).unwrap());
        let range = fit.dogma.value(module, effect.attribute(EffectAttribute::Range).unwrap());
        let fuel = fit.dogma.value(module, ATTR_CONSUMPTION_TYPE);
        let units = fit.dogma.value(module, ATTR_CONSUMPTION_QUANTITY);
        let need = fit.dogma.value(module, effect.attribute(EffectAttribute::Discharge).unwrap_or(ATTR_CAPACITOR_NEED));
        let positive = [ATTR_MAX_TARGET_RANGE, ATTR_SCAN_RESOLUTION, ATTR_BASE_WARP_SPEED, ATTR_WARP_SPEED_MULTIPLIER];
        if !duration.is_finite() || duration <= 0.0 || !range.is_finite() || range < 0.0
            || fuel != f64::from(fuel_type) || !units.is_finite() || units <= 0.0 || units.ceil() * 3.0 > f64::from(quantity)
            || !need.is_finite() || need < 0.0 || fit.dogma.value(Key::Ship, ATTR_CAPACITOR_CAPACITY) < need * 3.0
            || (fit.dogma.value(Key::Ship, ATTR_IS_CAPITAL_SIZE) > 0.0) != capital
            || !positive.iter().all(|&attr| { let v = fit.dogma.value(Key::Ship, attr); v.is_finite() && v > 0.0 })
            || (index == 0 && (fit.dogma.value(Key::Ship, can_cloak) <= 0.0 || fit.dogma.value(Key::Ship, disallow_cloaking) > 0.0 || fit.dogma.value(module, early_deactivation) > 0.0))
            || (capital && reference.is_some_and(|(_, baseline)| duration <= baseline)) {
            reject!(format!("effective fit rejected: duration={duration} range={range} fuel={fuel}/{fuel_type} units={units}/{quantity} need={need} capacity={} capital={} ship_positive={:?} can_cloak={} disallow_cloaking={} early_deactivation={} reference={reference:?}",
                fit.dogma.value(Key::Ship, ATTR_CAPACITOR_CAPACITY), fit.dogma.value(Key::Ship, ATTR_IS_CAPITAL_SIZE),
                positive.map(|attr| (attr, fit.dogma.value(Key::Ship, attr))), fit.dogma.value(Key::Ship, can_cloak),
                fit.dogma.value(Key::Ship, disallow_cloaking), fit.dogma.value(module, early_deactivation)));
        }
        if let Some(seconds) = capture_seconds {
            let (_, required) = paid_capture_budget(seconds, duration, units.ceil() as i64);
            let stock = i64::from(quantity).max(required);
            let fuel_volume = sde.types.get(fuel_type).and_then(|ty| ty.volume).expect("SDE fuel volume");
            let hub_count = match index { 0 => 1.0, 1 => 2.0, _ => 0.0 };
            let occupied = fuel_volume * stock as f64 + candidate.hub_volume * hub_count;
            let capacity = fit.dogma.value(Key::Ship, ATTR_CAPACITY);
            if !capacity.is_finite() || occupied > capacity {
                reject!(format!("native initial cargo exceeds fitted capacity: required={occupied} capacity={capacity} fuel={stock}"));
            }
            assert_eq!(db.execute("UPDATE game.items SET quantity=$3 WHERE item_id=$1 AND owner_id=$2 AND location_id=$4 AND flag_id=$5 AND type_id=$6",
                &[&ids.fuel[index], &ids.characters[index], &stock, &ids.ships[index], &FLAG_CARGO, &fuel_type]).await.unwrap(), 1);
            eprintln!("recon fixture selected pilot={index} ship_type={ship_type} module_type={module_type} fuel_type={fuel_type} units={} duration_ms={duration} initial_stock={stock}",units.ceil() as i64);
        }
        if capture_seconds.is_none() {
            eprintln!("recon fixture selected pilot={index} ship_type={ship_type} module_type={module_type} fuel_type={fuel_type} units={} duration_ms={duration} initial_stock={quantity}",units.ceil() as i64);
        }
        return (module_type, duration);
        }
        }
        }
    }
    panic!("SDE contains no viable {} Entosis fit (pilot {index}, projection={check_projection}, reference={reference:?}); candidates total={} noncapital={} capital={} capital_with_duration_modifier={} eligible={eligible} cloaks={} assistance={}; rejection counts and example candidates: {rejections:#?}",
        if capital { "capital" } else { "noncapital" }, candidates.len(),
        candidates.iter().filter(|c| !c.capital).count(), candidates.iter().filter(|c| c.capital).count(),
        candidates.iter().filter(|c| c.capital && c.duration_modifier).count(), cloaks.len(), assistance.len());
}

async fn projection_changes_capital(db: &Db, sde: &Arc<Sde>, ids: Ids, ty: i32, source: &crate::services::fit::Fit) -> bool {
    use infinity_core::consts::dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_CAPACITOR_NEED, ATTR_CONSUMPTION_QUANTITY, ATTR_MAX_TARGET_RANGE, ATTR_SCAN_RESOLUTION};
    use crate::services::{effects::{EffectKind, projection::Projection, registry::{self, EffectAttribute, EffectFlag}}, fit::{Fit}};
    use infinity_dogma::Key;
    let target = Fit::load(db, sde.clone(), ids.characters[2], ids.ships[2]).await.expect("load capital fit");
    for entry in sde.types.get(ty).unwrap().effects() {
        let Some(effect) = registry::resolve(sde, entry.effect_id) else { continue };
        if !matches!(effect.kind, EffectKind::Projected { .. }) || !effect.has(EffectFlag::Assistance) { continue; }
        if ![EffectAttribute::Duration, EffectAttribute::Range].iter().all(|&key| effect.attribute(key).is_some_and(|attr| {
            let value = source.dogma.value(Key::Module(ids.assistance), attr); value.is_finite() && value > 0.0
        })) { continue; }
        let key = Key::Module(ids.assistance);
        let duration = source.dogma.value(key, effect.attribute(EffectAttribute::Duration).unwrap());
        let window = std::time::Duration::from_secs(10).as_millis() as f64;
        let need = source.dogma.value(key, effect.attribute(EffectAttribute::Discharge).unwrap_or(ATTR_CAPACITOR_NEED));
        let cycles = (window / duration).ceil().max(1.0);
        if !need.is_finite() || need < 0.0 || source.dogma.value(key, ATTR_CONSUMPTION_QUANTITY) != 0.0
            || source.dogma.value(Key::Ship, ATTR_CAPACITOR_CAPACITY) < need * cycles
            || (duration < window && effect.has(EffectFlag::DisallowAutoRepeat)) { continue; }
        let Some(row) = sde.dogma.effect(entry.effect_id) else { continue };
        let mut values = Vec::new();
        let mut attributes = Vec::new();
        for modifier in row.modifiers().iter().filter(|m| m.domain == "targetID") {
            let source_attr = infinity_sde::dogma::python_effects::projected_interim_source(modifier.modifying).unwrap_or(modifier.modifying);
            let value = source.dogma.value(Key::Module(ids.assistance), source_attr);
            if !value.is_finite() { continue; }
            if !values.iter().any(|&(attr, _)| attr == modifier.modifying) { values.push((modifier.modifying, value)); }
            if modifier.func == "ItemModifier" && [ATTR_MAX_TARGET_RANGE, ATTR_SCAN_RESOLUTION].contains(&modifier.modified) {
                let before = target.dogma.value(Key::Ship, modifier.modified);
                if before.is_finite() && before > 0.0 { attributes.push(modifier.modified); }
            }
        }
        if attributes.is_empty() { continue; }
        let projection = Projection { source_ship: ids.ships[0], source: crate::services::effects::projection::ProjectionSource::Module(ids.assistance), source_type: ty,
            effect_id: entry.effect_id, kind: effect.kind, until_ms: i64::MAX, values, charge_values: Vec::new(), charge_type: None, resistance_attribute: None, scramble: None };
        let projected = Fit::load_projected(db, sde.clone(), ids.characters[2], ids.ships[2], vec![projection]).await.expect("evaluate capital projection");
        if attributes.iter().any(|&attr| {
            let before = target.dogma.value(Key::Ship, attr);
            let after = projected.dogma.value(Key::Ship, attr);
            after.is_finite() && after != before
        }) { return true; }
    }
    false
}

struct Candidate {
    ship: i32, module: i32, fuel: i32, quantity: i32,
    capital: bool, duration_modifier: bool, period: f64, capacitor: f64, hub_room: f64, hub_volume: f64,
}

fn entosis_candidates(sde: &Sde) -> Vec<Candidate> {
    use infinity_core::consts::dogma::*;
    use crate::services::{effects::registry::{self, EffectAttribute}};
    use infinity_dogma::base_attribute;
    let base = |ty, attr| base_attribute(sde.types.get(ty), sde.dogma.attribute(attr), attr);
    let effect = registry::resolve(sde, EFFECT_ENTOSIS_LINK).expect("Entosis effect metadata");
    let duration = effect.attribute(EffectAttribute::Duration).expect("Entosis duration attribute");
    let range = effect.attribute(EffectAttribute::Range).expect("Entosis range attribute");
    let discharge = effect.attribute(EffectAttribute::Discharge).unwrap_or(ATTR_CAPACITOR_NEED);
    let multiplier = sde.dogma.attributes_by_name("entosisDurationMultiplier").next().expect("SDE Entosis duration multiplier").attribute_id;
    let hi_power: Vec<_> = sde.dogma.effects_by_name("hiPower").map(|e| e.effect_id).collect();
    let hub_volume = sde.types.get(sde.sovereignty.hub().type_id).and_then(|t| t.volume).expect("Hub volume");
    assert!(hub_volume.is_finite() && hub_volume >= 0.0);
    let mut candidates = Vec::new();
    for module in sde.types.iter().filter(|t| t.category_id == Some(CATEGORY_MODULE)
        && t.effects().iter().any(|e| e.effect_id == EFFECT_ENTOSIS_LINK)
        && t.effects().iter().any(|e| hi_power.contains(&e.effect_id))
        && t.effects().iter().any(|e| e.effect_id == EFFECT_ONLINE as i32)) {
        let period = base(module.type_id, duration);
        let distance = base(module.type_id, range);
        let need = base(module.type_id, discharge);
        let fuel = base(module.type_id, ATTR_CONSUMPTION_TYPE);
        let units = base(module.type_id, ATTR_CONSUMPTION_QUANTITY);
        if !period.is_finite() || period <= 0.0 || !distance.is_finite() || distance < 0.0
            || !need.is_finite() || need < 0.0 || !fuel.is_finite() || fuel <= 0.0
            || fuel.fract() != 0.0 || fuel > f64::from(i32::MAX)
            || !units.is_finite() || units <= 0.0 || units.ceil() > f64::from(i32::MAX / FIXTURE_FUEL_CYCLES) { continue; }
        let fuel_type = fuel as i32;
        let Some(fuel_volume) = sde.types.get(fuel_type).and_then(|t| t.volume).filter(|v| v.is_finite() && *v > 0.0) else { continue };
        let quantity = (units.ceil() as i32) * FIXTURE_FUEL_CYCLES;
        for ship in sde.types.iter().filter(|t| t.category_id == Some(CATEGORY_SHIP)) {
            let id = ship.type_id;
            let positive = [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP, ATTR_MASS, ATTR_MAX_VELOCITY, ATTR_CAPACITOR_CAPACITY, ATTR_RECHARGE_RATE, ATTR_MAX_TARGET_RANGE, ATTR_SCAN_RESOLUTION, ATTR_BASE_WARP_SPEED, ATTR_WARP_SPEED_MULTIPLIER];
            if !positive.iter().all(|&a| { let v = base(id, a); v.is_finite() && v > 0.0 })
                || base(id, ATTR_HI_SLOTS) < 1.0
                || base(id, ATTR_CPU_OUTPUT) < base(module.type_id, ATTR_CPU)
                || base(id, ATTR_POWER_OUTPUT) < base(module.type_id, ATTR_POWER)
                || base(id, ATTR_CAPACITOR_CAPACITY) < need * 3.0
                || !base(id, ATTR_CAPACITY).is_finite()
                || base(id, ATTR_CAPACITY) < fuel_volume * f64::from(quantity) { continue; }
            if crate::services::tests::fixture::skills::fixture_skills(sde, &[id, module.type_id]).is_none() { continue; }
            candidates.push(Candidate { ship: id, module: module.type_id, fuel: fuel_type, quantity,
                capital: base(id, ATTR_IS_CAPITAL_SIZE) > 0.0,
                duration_modifier: ship.modifiers(&sde.dogma, duration).any(|(effect, modifier)|
                    effect.effect_category == Some(0) && effect.name.as_deref() == Some("entosisDurationMultiply")
                    && modifier.func == "LocationRequiredSkillModifier" && modifier.domain == "shipID"
                    && modifier.op == infinity_core::consts::dogma::operations::OP_POST_MUL && modifier.modifying == multiplier
                    && modifier.skill.is_some_and(|skill| ATTR_REQUIRED_SKILLS.iter().any(|&attr| base(module.type_id, attr) == f64::from(skill)))),
                period, capacitor: base(id, ATTR_CAPACITOR_CAPACITY),
                hub_room: base(id, ATTR_CAPACITY) - fuel_volume * f64::from(quantity), hub_volume });
        }
    }
    candidates.sort_by(|a, b| a.period.total_cmp(&b.period)
        .then(b.duration_modifier.cmp(&a.duration_modifier))
        .then(a.capacitor.total_cmp(&b.capacitor)).then(a.ship.cmp(&b.ship)).then(a.module.cmp(&b.module)));
    candidates
}

fn cloak_candidates(sde: &Sde) -> Vec<i32> {
    use infinity_core::consts::dogma::{EFFECT_CLOAKING, EFFECT_CLOAKING_PROTOTYPE, EFFECT_CLOAKING_WARP_SAFE, EFFECT_ONLINE};
    let high: Vec<_> = sde.dogma.effects_by_name("hiPower").map(|e| e.effect_id).collect();
    let mut result: Vec<_> = sde.types.iter().filter(|ty| ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|e| [EFFECT_CLOAKING, EFFECT_CLOAKING_PROTOTYPE, EFFECT_CLOAKING_WARP_SAFE].contains(&e.effect_id))
        && ty.effects().iter().any(|e| e.effect_id == EFFECT_ONLINE as i32)
        && ty.effects().iter().any(|e| high.contains(&e.effect_id)))
        .map(|ty| ty.type_id).collect();
    result.sort_unstable();
    result
}

fn assistance_candidates(sde: &Sde) -> Vec<(i32, i32)> {
    use infinity_core::{consts::{FLAG_FITTING_FIRST, FLAG_MED_SLOT_FIRST, dogma::EFFECT_ONLINE}};
    use crate::{services::effects::{EffectKind, registry::{self, EffectAttribute, EffectFlag}}};
    let racks = [("hiPower", FLAG_HI_SLOT_FIRST + 2), ("medPower", FLAG_MED_SLOT_FIRST), ("loPower", FLAG_FITTING_FIRST)];
    let mut result: Vec<_> = sde.types.iter().filter(|ty| ty.category_id == Some(CATEGORY_MODULE)
        && ty.effects().iter().any(|e| e.effect_id == EFFECT_ONLINE as i32)
        && ty.effects().iter().any(|e| registry::resolve(sde, e.effect_id).is_some_and(|effect|
            matches!(effect.kind, EffectKind::Projected { .. }) && effect.has(EffectFlag::Assistance)
                && sde.dogma.effect(e.effect_id).is_some_and(|row| row.modifiers().iter().any(|modifier|
                    modifier.domain == "targetID" && modifier.func == "ItemModifier"
                    && [infinity_core::consts::dogma::ATTR_MAX_TARGET_RANGE, infinity_core::consts::dogma::ATTR_SCAN_RESOLUTION].contains(&modifier.modified)))
                && effect.attribute(EffectAttribute::Duration).is_some_and(|attr| ty.fit_attribute(attr).is_some_and(|v| v.is_finite() && v > 0.0))
                && effect.attribute(EffectAttribute::Range).is_some_and(|attr| ty.fit_attribute(attr).is_some_and(|v| v.is_finite() && v > 0.0)))))
        .filter_map(|ty| racks.iter().find(|(name, _)| sde.dogma.effects_by_name(name).any(|effect| ty.effects().iter().any(|e| e.effect_id == effect.effect_id)))
            .map(|(_, flag)| (ty.type_id, *flag))).collect();
    result.sort_unstable();
    result
}


pub(super) fn star_position(sde: &Sde, system: i64) -> [f64; 3] {
    let star = sde.map.celestials(system).find(|c| c.group_id == Some(i64::from(GROUP_SUN))).unwrap();
    [star.x.unwrap() + sde.sovereignty.hub().deploy.fixed_star_distance_m as f64, star.y.unwrap(), star.z.unwrap()]
}

pub(super) async fn cleanup(ids: Ids) {
    if ids.account == 0 { return; }
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut systems: Vec<_> = ids.systems.into_iter().chain(ids.network_systems).filter(|id| *id != 0).collect();
    systems.sort_unstable();systems.dedup();
    let _market = infinity_economy::market::lock().await;
    db.transaction(|tx, _: &mut ()| { let systems = systems.clone(); Box::pin(async move {
        let mut items: Vec<i64> = tx.query("SELECT hub_item_id FROM game.sov_history WHERE system_id=ANY($1) UNION SELECT item_id FROM game.sov_structures WHERE system_id=ANY($1)", &[&systems]).await?.iter().map(|r| r.get("hub_item_id")).collect();
        for &hub in &items {
            infinity_storage::dao::sov_upgrades::cancel_jobs(tx,hub).await?;
            #[cfg(feature="tests-services")]
            crate::services::exploration::upgrades::cancel(tx,hub).await?;
            for clock in infinity_storage::dao::sov_upgrades::sites::list(tx,hub).await? {
                if let Some(site)=clock.site_id {infinity_storage::dao::sov_upgrades::sites::retire(tx,site).await?;}
            }
        }
        for owner in ids.corps.into_iter().chain(ids.characters) {
            items.extend(infinity_storage::dao::items::loading::load_items(tx, infinity_storage::dao::items::loading::ItemQuery::Owner(owner)).await?.into_iter().map(|row|row.item_id));
        }
        for &system in &systems {
            for row in infinity_storage::dao::skyhooks::list(tx, Some(system), None).await? {
                infinity_storage::dao::skyhooks::cancel_jobs(tx,row.item_id).await?;
            }
        }
        let campaigns = infinity_storage::dao::sovereignty::campaigns::active(tx).await?;
        for campaign in campaigns.into_iter().filter(|row| systems.contains(&row.source_system_id)) {
            for node in infinity_storage::dao::sovereignty::nodes::list(tx, Some(campaign.campaign_id), None).await? {
                infinity_storage::dao::sovereignty::nodes::remove(tx, &node).await?;
            }
            crate::scheduler::cancel(tx, &format!("sovereignty:campaign:{}", campaign.campaign_id)).await?;
        }
        tx.execute("DELETE FROM game.sov_campaigns WHERE source_system_id=ANY($1)", &[&systems]).await?;
        items.extend(ids.ships); items.extend(ids.sources); items.extend(ids.modules); items.extend(ids.fuel); items.push(ids.cloak); items.push(ids.assistance); items.sort_unstable(); items.dedup();
        items.extend(ids.analyzers.into_iter().filter(|id| *id != 0));
        for root in infinity_storage::dao::items::persistent_debris::deadline_jobs(tx,&items).await? {
            crate::scheduler::cancel(tx,&crate::services::inventory::persistent_debris::job_id(root)).await?;
        }
        for item in &items { crate::scheduler::cancel(tx, &crate::services::sovereignty::jobs::destruct_id(*item)).await?; }
        for alliance in ids.alliances {
            crate::scheduler::cancel(tx, &crate::services::sovereignty::jobs::policy_id(alliance)).await?;
            crate::scheduler::cancel(tx, &crate::services::sovereignty::windows::id(alliance)).await?;
        }
        let boundary_systems: Vec<_> = systems.iter().map(ToString::to_string).collect();
        tx.execute("DELETE FROM game.jobs WHERE kind='sovereignty.window_boundary' AND split_part(job_id,':',3)=ANY($1)", &[&boundary_systems]).await?;
        tx.execute("DELETE FROM game.sov_windows WHERE system_id=ANY($1)", &[&systems]).await?;
        tx.execute("DELETE FROM game.sov_link_source_changes WHERE character_id=ANY($1)", &[&&ids.characters[..]]).await?;
        tx.execute("DELETE FROM game.sov_link_sources WHERE character_id=ANY($1)", &[&&ids.characters[..]]).await?;
        tx.execute("DELETE FROM game.sov_capture_targets WHERE system_id=ANY($1)", &[&systems]).await?;
        tx.execute("DELETE FROM game.sov_structures WHERE system_id=ANY($1)", &[&systems]).await?;
        tx.execute("DELETE FROM game.sov_history WHERE system_id=ANY($1)", &[&systems]).await?;
        tx.execute("DELETE FROM game.sov_systems WHERE system_id=ANY($1)", &[&systems]).await?;
        tx.execute("DELETE FROM game.sov_alliance_policy WHERE alliance_id=ANY($1)", &[&&ids.alliances[..]]).await?;
        let initialized: Vec<_> = ids.systems.iter().zip(ids.development_present).chain(ids.network_systems.iter().zip(ids.network_development_present))
            .filter_map(|(&system,present)| (system!=0 && !present).then_some(system)).collect();
        tx.execute("DELETE FROM game.sov_development_checkpoints WHERE system_id=ANY($1)", &[&initialized]).await?;
        tx.execute("DELETE FROM game.sov_development WHERE system_id=ANY($1)", &[&initialized]).await?;
        tx.execute("DELETE FROM game.notifications WHERE receiver_id=ANY($1)", &[&&ids.characters[..]]).await?;
        tx.execute("DELETE FROM game.alliance_history WHERE corporation_id=ANY($1)", &[&&ids.corps[..]]).await?;
        tx.execute("DELETE FROM game.alliance_applications WHERE corporation_id=ANY($1) OR alliance_id=ANY($2)", &[&&ids.corps[..], &&ids.alliances[..]]).await?;
        tx.execute("DELETE FROM game.bills WHERE debtor_id=ANY($1)", &[&&ids.alliances[..]]).await?;
        tx.execute("DELETE FROM game.bill_autopay WHERE owner_id=ANY($1)", &[&&ids.alliances[..]]).await?;
        tx.execute("DELETE FROM game.corp_wallets WHERE corporation_id=ANY($1)", &[&&ids.corps[..]]).await?;
        tx.execute("DELETE FROM game.items WHERE item_id=ANY($1)", &[&items]).await?;
        tx.execute("DELETE FROM game.skills WHERE character_id=ANY($1)", &[&&ids.characters[..]]).await?;
        tx.execute("DELETE FROM game.characters WHERE character_id=ANY($1) AND user_id=$2", &[&&ids.characters[..], &ids.account]).await?;
        tx.execute("DELETE FROM game.corporations WHERE corporation_id=ANY($1)", &[&&ids.corps[..]]).await?;
        tx.execute("DELETE FROM game.alliances WHERE alliance_id=ANY($1)", &[&&ids.alliances[..]]).await?;
        tx.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&ids.account]).await?;
        Ok::<_, infinity_storage::Error>(())
    })}, |(), ()| async move { Ok(()) }).await.unwrap();
    for corporation in ids.corps {
        crate::services::tests::fixture::cleanup_corporation(&db,corporation,&[],0).await.unwrap();
    }
}

/// Immutable exact identity evidence, written before the first fixture commit.
/// Failure rolls back the account and all initial business rows together.
async fn record_identity(ex:&(impl infinity_storage::Executor+?Sized),ids:&Ids)->Result<(),infinity_storage::Error> {
    let path=std::env::var_os("INFINITY_SKYHOOK_FIXTURE_EVIDENCE").ok_or_else(||infinity_storage::Error::Progress(anyhow::anyhow!("skyhook fixture requires a unique INFINITY_SKYHOOK_FIXTURE_EVIDENCE path")))?;
    let stage=if ids.network_systems.iter().any(|id|*id!=0) {"before_workforce_fixture_commit"} else {"before_initial_fixture_commit"};
    crate::services::tests::fixture::identity::record(ex,std::path::Path::new(&path),stage,ids).await
}

pub(super) async fn cleanup_access_groups(groups:&[i64])->anyhow::Result<()> {
    if groups.is_empty() {return Ok(());}
    let db=Db::connect(&crate::tests::database::test_database()).await?;
    let groups=groups.to_vec();
    db.transaction(|tx,_:&mut ()| {let groups=groups.clone();Box::pin(async move {
        for group in groups {infinity_storage::dao::access_groups::delete(tx,group).await?;}
        Ok::<_,infinity_storage::Error>(())
    })},|(),()|async move {Ok(())}).await?;
    Ok(())
}

pub(super) fn record_outcome(ids:&Ids,groups:&[i64],scenario_ok:bool,cleanup_ok:bool)->anyhow::Result<()> {
    use std::io::Write;
    let path=std::path::PathBuf::from(std::env::var_os("INFINITY_SKYHOOK_FIXTURE_EVIDENCE").ok_or_else(||anyhow::anyhow!("missing skyhook identity evidence path"))?).with_extension("outcome.json");
    let bytes=serde_json::to_vec_pretty(&serde_json::json!({"stage":"cleanup_finished","ids":ids,"access_groups":groups,
        "scenario_ok":scenario_ok,"cleanup_ok":cleanup_ok}))?;
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(&bytes)?;file.sync_all()?;
    Ok(())
}
