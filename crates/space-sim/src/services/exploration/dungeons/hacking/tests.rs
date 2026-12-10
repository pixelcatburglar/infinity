//! Player minigame terminals against lawful, retained authored scenes. These
//! scenarios exercise failure mechanics, not the independently tested upgrade
//! generator. Drone scenes use the package's real drone-region topology.
use super::*;
use crate::services::{hacking as minigame, tests::fixture};
use crate::services::effects::tests::fixture as actors;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_MED_SLOT_FIRST};
use infinity_service::identity::Identity;
use std::time::Duration;

#[derive(Clone, Copy)]
enum KindOfScene { Detected, Expedition, Pirate }
struct Scene {
    client: Client,
    _peer: tokio::net::TcpStream,
    owner: fixture::ShipFixture,
    site: i64,
    system: i64,
    weapon: fixture::combat::Loadout,
}
impl Scene {
    async fn new(kind: KindOfScene) -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let world = World::new(db.clone(), sde.clone(), 1);
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        fixture::start_content_host(&config, &db, &sde, &world).await;
        let pin = crate::lua::content_policy("sov_upgrades").unwrap();
        let drone_regions = &pin.sov_upgrades().unwrap().drone_regions;
        let drone = !matches!(kind, KindOfScene::Pirate);
        let system = sde.map.public_systems().find(|row| row.security.is_some_and(|security|security <= 0.0)
            && row.region_id.is_some_and(|region|drone_regions.contains(&region) == drone)
            && system_info(&sde,row.solar_system_id).is_ok()).unwrap().solar_system_id;
        let layouts = crate::lua::content_policy(model::NAMESPACE).unwrap();
        let dungeon = layouts.exploration_dungeons().unwrap().sites.values().filter(|definition| {
            !definition.container_failures.is_empty() && match kind {
                KindOfScene::Detected => matches!(definition.container_policy, model::ContainerPolicy::ObjectKeys { .. })
                    && definition.container_failures.iter().all(|p|p.destroy_after == Some(2) && p.response_wave.is_some()),
                KindOfScene::Expedition => definition.container_failures.iter().all(|p|p.destroy_after.is_none() && p.response_wave.is_some()),
                KindOfScene::Pirate => definition.container_failures.iter().all(|p|p.destroy_after == Some(2) && p.response_wave.is_none()),
            }
        }).filter_map(|definition|sde.dungeons.get(definition.id))
            .filter(|dungeon|!matches!(kind,KindOfScene::Pirate) || dungeon.archetype == Some(ARCHETYPE_DATA))
            .max_by_key(|dungeon|dungeon.difficulty.unwrap_or(1)).unwrap();
        let id = infinity_storage::dao::exploration::next_site_id(&db).await.unwrap();
        let mut site = new_site(id,system,exploration_site_position(&sde,system),Kind::Signature,STRENGTH_RADAR,1.0,&mut HashSet::new());
        site.dungeon_id = Some(dungeon.id);
        site.name_id = dungeon.name_id;
        site.difficulty = dungeon.difficulty.unwrap_or(1);
        site.faction = dungeon.faction_id;
        bind_new(&mut site).unwrap();
        save_site(&db,&site).await.unwrap();
        state().sites.insert(site.id,site.clone());
        let mut scene = None;
        let result = crate::tests::catch_scenario(async {
            scene = Some(Self::player(&db,&sde,&world,site.id).await);
            let current = scene.as_ref().unwrap();
            super::super::arrive(&current.client.db,&current.client.world,site.id,None).await.unwrap();
        }).await;
        if let Err(panic) = result {
            let _cleanup = crate::tests::catch_scenario(async {
                if let Some(scene) = scene.take() { scene.cleanup().await; }
                else { Self::cleanup_site(&db,&world,site.id).await; }
            }).await;
            std::panic::resume_unwind(panic);
        }
        scene.unwrap()
    }
    async fn player(db:&Db,sde:&Arc<Sde>,world:&Arc<World>,site:i64) -> Self {
        let snapshot = state().sites[&site].clone();
        let system = snapshot.system;
        let hull = fixture::combat::named(sde,"Caracal");
        assert_eq!(sde.types.get(hull).unwrap().category_id,Some(CATEGORY_SHIP));
        let analyzer = sde.types.iter().filter(|ty|ty.published == Some(true)
            && ty.name.as_deref().is_some_and(|name|name.starts_with("Data Analyzer "))
            && matches!(minigame::required_analyzer_skill(ty),Ok(Some(infinity_core::consts::SKILL_HACKING))))
            .min_by(|a,b|a.attribute(1910).unwrap_or(0.0).total_cmp(&b.attribute(1910).unwrap_or(0.0))).unwrap().type_id;
        let mut owner = fixture::create_ship(db,hull,fixture::ShipLocation::Space {system},&[fixture::ShipItemSpec {
            type_id:analyzer,flag_id:FLAG_MED_SLOT_FIRST,quantity:1,singleton:true,online:true,attributes:&[],
        }]).await.unwrap();
        let mut weapon = None;
        let mut connection = None;
        let result = crate::tests::catch_scenario(async {
            let base = std::env::var_os("INFINITY_HACK_FIXTURE_EVIDENCE")
                .expect("unique INFINITY_HACK_FIXTURE_EVIDENCE base path");
            let mut path = std::path::PathBuf::from(base).into_os_string();
            path.push(format!(".{}.json",owner.character));
            fixture::identity::record(db,std::path::Path::new(&path),"before_hacking_player_equipment",
                serde_json::json!({"site":site,"system":system,"account":owner.account,
                    "character":owner.character,"ship":owner.ship})).await.unwrap();
            eprintln!("hacking fixture site={site} system={system} account={} character={} ship={}",
                owner.account,owner.character,owner.ship);
            for (skill,level,points) in fixture::skills::fixture_skills(sde,&[hull,analyzer]).unwrap() {
                infinity_storage::dao::skills::training::set_level(db,owner.character,skill,level,points).await.unwrap();
            }
            let (character,ship) = (owner.character,owner.ship);
            let equipped = db.transaction(|tx,_:&mut ()| {
                let sde = sde.clone();
                Box::pin(async move {
                    let loadout = fixture::combat::equip_loadout(tx,&sde,character,ship,None,fixture::combat::Profile::Missile).await?;
                    let items = infinity_storage::dao::items::loading::load_items(tx,
                        infinity_storage::dao::items::loading::ItemQuery::Location(ship)).await.map_err(infinity_service::call::db_err)?
                        .into_iter().map(|item|item.item_id).collect::<Vec<_>>();
                    Ok::<_,CallError>((loadout,items))
                })
            },|value,()|async move {Ok(value)}).await.unwrap();
            for item in equipped.1 { if !owner.items.contains(&item) { owner.items.push(item); } }
            weapon = Some(equipped.0);
            let mut ball = actors::ball(owner.ship,hull,owner.character,Some(owner.character),0.0);
            ball.pos = snapshot.pos;
            actors::admit(db,world,system,ball).await;
            fixture::bind_cold(world,system,hull,&[(owner.character,owner.ship)]).await;
            let (mut client,peer) = crate::services::tests::client_with_sde(db.clone(),owner.character,sde.clone()).await;
            client.world = world.clone();
            client.session.apply(vec![("shipid",Value::Int(owner.ship)),("solarsystemid",Value::Int(system)),("stationid",Value::None)]);
            connection = Some((client,peer));
        }).await;
        if let Err(panic) = result {
            let _cleanup = crate::tests::catch_scenario(async {
                fixture::cleanup_ship(db,Some(world),owner).await.unwrap();
            }).await;
            std::panic::resume_unwind(panic);
        }
        let (client,peer) = connection.unwrap();
        Self {client,_peer:peer,owner,site,system,weapon:weapon.unwrap()}
    }
    fn cans(&self) -> Vec<i64> {state().sites[&self.site].containers.clone().unwrap()}
    async fn start(&mut self,can:i64) -> Result<Value,CallError> {
        let position = self.client.world.ball(self.system,can).await.unwrap().pos;
        super::super::super::upgrades::tests::park(&self.client.world,self.system,self.owner.ship,position).await;
        let (sender,_receiver) = tokio::sync::mpsc::unbounded_channel();
        minigame::start(&Identity::from_session(&self.client.session),&self.client.db,&self.client.world,&self.client.sde,
            Some(self.system),sender,self.owner.account,self.owner.items[0],Some(can),|_|Ok(())).await
    }
    async fn quit(&mut self) {
        minigame::dispatch(&mut self.client,&Call { request: None,service:"hackingMgr",method:"QuitHackingAttempt",args:&[],
            kwargs:&Value::None,bound:false,bind_params:None}).await.unwrap().unwrap();
    }
    async fn failure(&self,can:i64) -> dao::Failure {
        dao::load(&self.client.db,self.site,false).await.unwrap().unwrap()[&can].clone()
    }
    fn response(&self,can:i64) -> Response {state().sites[&self.site].run.responses[&can].clone()}
    async fn defeat(&mut self,can:i64) {
        let response = self.response(can);
        assert!(!response.members.is_empty());
        for target in response.members {
            let mut position = self.client.world.ball(self.system,target).await.unwrap().pos;
            position[0] += 1_000.0;
            super::super::super::upgrades::tests::park(&self.client.world,self.system,self.owner.ship,position).await;
            fixture::combat::kill(&mut self.client,&self.weapon,target).await;
            assert!(self.client.world.ball(self.system,target).await.is_none());
        }
        tokio::time::timeout(Duration::from_secs(10),async {
            while !self.failure(can).await.response_cleared {tokio::time::sleep(Duration::from_millis(20)).await;}
        }).await.unwrap();
    }
    async fn reload(&mut self) {
        let old = self.client.world.clone();
        old.quiesce_loaded().await;
        old.flush_positions().await.unwrap();
        // Drop only this scene's process projection, as a process restart does.
        // The next actor reconstructs from the untouched committed site row.
        state().sites.remove(&self.site);
        state().loaded.remove(&self.system);
        self.client.world = World::new(self.client.db.clone(),self.client.sde.clone(),1);
        let hull = infinity_storage::dao::items::loading::load_items(&self.client.db,
            infinity_storage::dao::items::loading::ItemQuery::Id(self.owner.ship)).await.unwrap()[0].type_id;
        let mut ball = actors::ball(self.owner.ship,hull,self.owner.character,Some(self.owner.character),0.0);
        ball.pos = infinity_storage::dao::exploration::lock_site(&self.client.db,self.site).await.unwrap().unwrap().pos;
        actors::admit(&self.client.db,&self.client.world,self.system,ball).await;
        fixture::bind_cold(&self.client.world,self.system,hull,&[(self.owner.character,self.owner.ship)]).await;
        super::super::arrive(&self.client.db,&self.client.world,self.site,None).await.unwrap();
    }
    async fn cleanup_site(db:&Db,world:&World,id:i64) {
        let site = state().sites.remove(&id);
        let site = match site {
            Some(site) => Some(site),
            None => infinity_storage::dao::exploration::lock_site(db,id).await.unwrap().map(site_from_row),
        };
        if let Some(site) = site {
            for can in site.containers.iter().flatten() {
                infinity_storage::dao::exploration::delete_container(db,*can).await.unwrap();
                world.remove_ball(site.system,*can).await;
            }
            for npc in site.npcs.iter().flatten() {world.remove_ball(site.system,*npc).await;}
            world.with(site.system,move |actor| {
                for ball in site.run.scenery.iter() {actor.remove_ball(ball.id);}
                actor.remove_dungeon_regions(id);
            }).await;
        }
        infinity_storage::dao::exploration::delete_site(db,id).await.unwrap();
    }
    async fn cleanup(self) {
        let site = crate::tests::catch_scenario(Self::cleanup_site(&self.client.db,&self.client.world,self.site)).await;
        let player = crate::tests::catch_scenario(async {
            fixture::cleanup_ship(&self.client.db,Some(&self.client.world),self.owner).await.unwrap();
        }).await;
        if let Err(panic) = site {std::panic::resume_unwind(panic);}
        if let Err(panic) = player {std::panic::resume_unwind(panic);}
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, deployed content and external flock; run exact serially"]
async fn detected_loss_quit_and_reload_keep_per_can_generation_and_destroy_only_failed_can() {
    let mut scene = Scene::new(KindOfScene::Detected).await;
    let mut second = None;
    let result = crate::tests::catch_scenario(async {
    let cans = scene.cans();
    assert_eq!(cans.len(),3);
    let label = scene.client.world.ball(scene.system,cans[0]).await.unwrap().slim.into_iter()
        .find(|(key,_)|*key == "name").map(|(_,value)|value).expect("retained F label");
    scene.start(cans[0]).await.unwrap();
    assert_eq!(scene.client.world.ball(scene.system,cans[0]).await.unwrap().slim.into_iter()
        .find(|(key,_)|*key == "name").map(|(_,value)|value),Some(label));
    minigame::tests::failures::lose(&mut scene.client).await;
    let first = scene.failure(cans[0]).await;
    assert_eq!((first.failures,first.response_generation,first.destroyed),(1,1,false));
    let roster = scene.response(cans[0]).members;
    scene.quit().await;
    assert_eq!(scene.failure(cans[0]).await.failures,1);
    assert_eq!(scene.response(cans[0]).members,roster);
    assert!(scene.start(cans[0]).await.is_err(),"active real response blocks retry");
    scene.defeat(cans[0]).await;
    scene.reload().await;
    assert_eq!(scene.failure(cans[0]).await.failures,1);
    assert!(!state().sites[&scene.site].run.responses.contains_key(&cans[0]));
    scene.start(cans[1]).await.unwrap(); scene.quit().await;
    let unrelated = scene.response(cans[1]).members;
    scene.start(cans[0]).await.unwrap(); scene.quit().await; scene.quit().await;
    assert_eq!(scene.failure(cans[0]).await.failures,2);
    assert!(scene.failure(cans[0]).await.destroyed);
    assert!(scene.client.world.ball(scene.system,cans[0]).await.is_none());
    assert!(infinity_storage::dao::exploration::containers(&scene.client.db,&[cans[0]]).await.unwrap().is_empty());
    assert!(infinity_storage::dao::items::loading::load_items(&scene.client.db,
        infinity_storage::dao::items::loading::ItemQuery::Location(cans[0])).await.unwrap().is_empty());
    assert_eq!(scene.cans(),cans,"destroyed slots retain object-key provenance");
    for npc in unrelated {assert!(scene.client.world.ball(scene.system,npc).await.is_some());}
    assert!(scene.client.world.ball(scene.system,cans[2]).await.is_some());
    assert!(state().sites[&scene.site].hacked.is_empty());
    assert!(!infinity_storage::dao::exploration::is_complete(&scene.client.db,scene.site).await.unwrap(),"destroying a required can is not a successful site terminal");
    assert!(crate::services::exploration::landing::tests::site_completions(&scene.client.db,scene.site).await.is_empty(),"failed destruction emits no successful site completion");
    // Two genuine players may hold games on one can. Both accepted terminals
    // count, even though the first failure's response is already alive.
    second = Some(Scene::player(&scene.client.db,&scene.client.sde,&scene.client.world,scene.site).await);
    let other = second.as_mut().unwrap();
    let (first_start,second_start) = tokio::join!(scene.start(cans[2]),other.start(cans[2]));
    first_start.unwrap(); second_start.unwrap();
    assert_eq!(scene.failure(cans[2]).await.pending.len(),2);
    scene.quit().await; scene.quit().await;
    assert_eq!(scene.failure(cans[2]).await.failures,1);
    let cohort = scene.response(cans[2]).members;
    other.quit().await; other.quit().await;
    let failure = scene.failure(cans[2]).await;
    assert_eq!(failure.failures,2);
    assert!(failure.pending.is_empty() && failure.destroyed);
    assert!(scene.client.world.ball(scene.system,cans[2]).await.is_none());
    for npc in cohort { assert!(scene.client.world.ball(scene.system,npc).await.is_none()); }
    }).await;
    let second_cleanup = crate::tests::catch_scenario(async {
        if let Some(other) = second {
            fixture::cleanup_ship(&other.client.db,Some(&other.client.world),other.owner).await.unwrap();
        }
    }).await;
    let cleanup = crate::tests::catch_scenario(scene.cleanup()).await;
    if let Err(panic) = result {std::panic::resume_unwind(panic);}
    if let Err(panic) = second_cleanup {std::panic::resume_unwind(panic);}
    if let Err(panic) = cleanup {std::panic::resume_unwind(panic);}
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, deployed content and external flock; run exact serially"]
async fn drone_expedition_two_quits_keep_can_and_advance_only_defeated_response() {
    let mut scene = Scene::new(KindOfScene::Expedition).await;
    let result = crate::tests::catch_scenario(async {
    let can = scene.cans()[0];
    scene.start(can).await.unwrap(); scene.quit().await;
    scene.defeat(can).await;
    scene.start(can).await.unwrap(); scene.quit().await;
    let failure = scene.failure(can).await;
    assert_eq!((failure.failures,failure.response_generation,failure.destroyed),(2,2,false));
    assert!(scene.client.world.ball(scene.system,can).await.is_some());
    assert!(!scene.response(can).members.is_empty());
    scene.quit().await;
    assert_eq!(scene.failure(can).await.response_generation,2);
    }).await;
    let cleanup = crate::tests::catch_scenario(scene.cleanup()).await;
    if let Err(panic) = result {std::panic::resume_unwind(panic);}
    if let Err(panic) = cleanup {std::panic::resume_unwind(panic);}
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, deployed content and external flock; run exact serially"]
async fn ordinary_pirate_two_quits_destroy_can_without_response() {
    let mut scene = Scene::new(KindOfScene::Pirate).await;
    let result = crate::tests::catch_scenario(async {
    let can = scene.cans()[0];
    scene.start(can).await.unwrap(); scene.quit().await;
    assert!(state().sites[&scene.site].run.responses.is_empty());
    scene.start(can).await.unwrap(); scene.quit().await;
    let failure = scene.failure(can).await;
    assert_eq!((failure.failures,failure.response_generation,failure.destroyed),(2,0,true));
    assert!(scene.client.world.ball(scene.system,can).await.is_none());
    assert!(state().sites[&scene.site].hacked.is_empty());
    }).await;
    let cleanup = crate::tests::catch_scenario(scene.cleanup()).await;
    if let Err(panic) = result {std::panic::resume_unwind(panic);}
    if let Err(panic) = cleanup {std::panic::resume_unwind(panic);}
}
