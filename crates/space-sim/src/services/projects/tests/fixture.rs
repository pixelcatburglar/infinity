//! Real corporation members, authenticated sessions and authored policy startup.
//! Fixtures use the shared service factories and select funding via corpRegistry;
//! no project, contribution, payment or progress event is inserted by the fixture.
use std::{path::PathBuf, sync::Arc};
use marshal::Value;
use infinity_core::consts::{ACCOUNT_CASH, ROLE_DIRECTOR};
use crate::{client::Client, db::Db, gateway::Gateway, services::tests::{self, fixture}};

pub(super) struct Pilot {
    pub ids: fixture::Fixture,
    pub client: Client,
    pub _peer: tokio::net::TcpStream,
    pub application: [u8; 16],
    pub notifications: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>,
}
pub(super) struct Scene {
    pub db: Db,
    pub gateway: Arc<Gateway>,
    pub pilots: Vec<Pilot>,
    pub streams: Vec<crate::gateway::tests::NoticeStream>,
    pub corporation: i64,
    pub foreign_corporation: i64,
    pub station: i64,
    pub office: i64,
    pub funding_key: i32,
    root: PathBuf,
    freelance: bool,
}
fn copy_published_scripts(source: &std::path::Path, destination: &std::path::Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_published_scripts(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}
impl Scene {
    pub(super) async fn new() -> Self {
        Self::new_with_locations(None).await
    }
    pub(super) async fn new_with_locations(
        choose:Option<fn(&infinity_sde::Sde)->(i64,i64,i32)>,
    ) -> Self {
        Self::initialize(choose,false).await
    }
    pub(super) async fn freelance() -> Self {
        Self::initialize(None,true).await
    }
    async fn initialize(
        choose:Option<fn(&infinity_sde::Sde)->(i64,i64,i32)>, freelance:bool,
    ) -> Self {
        crate::tests::init_config();
        let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        config.lua.call_budget_ms = config.lua.call_budget_ms.max(10_000);
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let registry = crate::progress::Registry::new(
            vec![crate::progress::lua_observer], vec![super::super::progress::registration()],
        ).unwrap();
        let registry = crate::progress::tests::fixture_registry(&db, registry).await;
        let db = db.with_progress_registry(registry);
        let (first, peer) = tests::client(db.clone(), 0).await;
        let selected=choose.map(|select|select(&first.sde));
        let station = selected.map(|(station,_,_)|station)
            .unwrap_or_else(||first.sde.map.stations().min_by_key(|station| station.station_id).unwrap().station_id);
        let system = first.sde.map.station(station).unwrap().solar_system_id.unwrap();
        let world = first.world.clone();
        let sde = first.sde.clone();
        drop((first, peer));
        let retained:Option<serde_json::Value>=std::env::var_os("INFINITY_PROJECTS_RESTART_INPUT")
            .map(|path|serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap());
        let (ids,corporation,foreign_corporation,funding_key)=if let Some(retained)=&retained{
            let ids=retained["pilots"].as_array().unwrap().iter().map(|row|fixture::Fixture{
                account:row["account"].as_i64().unwrap(),character:row["character"].as_i64().unwrap(),
            }).collect::<Vec<_>>();
            assert_eq!(ids.len(),4);assert_eq!(retained["station"],station);
            (ids,retained["corporation"].as_i64().unwrap(),retained["foreign_corporation"].as_i64().unwrap(),
                i32::try_from(retained["funding_key"].as_i64().unwrap()).unwrap())
        }else{
            let mut ids=Vec::new();for _ in 0..4{ids.push(fixture::create(&db).await.unwrap());}
            use infinity_core::consts::{CATEGORY_SKILL,dogma::{ATTR_SKILL_TIME_CONSTANT,MAX_SKILL_LEVEL}};
            let add=sde.dogma.effects_by_name("corporationMemberLimitBonus").next().unwrap().effect_id;
            let multiply=sde.dogma.effects_by_name("corporationManagementSkillBoostCorporationMemberBonus").next().unwrap().effect_id;
            let bonus=sde.dogma.attributes_by_name("corporationMemberBonus").next().unwrap();
            let base=sde.dogma.attributes_by_name("corporationMemberLimit").next().unwrap().default_value.unwrap();
            let level=MAX_SKILL_LEVEL;
            let management=sde.types.iter().find(|ty|ty.category_id==Some(CATEGORY_SKILL)
                && ty.effects().iter().any(|e|e.effect_id==add)&&ty.effects().iter().any(|e|e.effect_id==multiply)
                && ty.fit_attribute(ATTR_SKILL_TIME_CONSTANT).is_some_and(|rank|rank.is_finite()&&rank>0.0)
                && ty.attribute(bonus.attribute_id).or(bonus.default_value).is_some_and(|v|v.is_finite()&&base+v*f64::from(level)>=ids.len() as f64))
                .expect("SDE management skill supporting the initial corporation");
            let mut plan:std::collections::BTreeMap<_,_>=fixture::skills::fixture_skills(&sde,&[management.type_id])
                .expect("initial CEO management prerequisites").into_iter().map(|(id,level,points)|(id,(Some(level),points))).collect();
            plan.insert(management.type_id,(Some(level),infinity_social::skills::formulas::sp_for_level(management.fit_attribute(ATTR_SKILL_TIME_CONSTANT).unwrap(),i64::from(level))));
            infinity_storage::dao::skills::training::write_skills(&db,ids[0].character,&plan).await.unwrap();
            let corporation=fixture::create_corporation(&db,ids[0].character,station).await.unwrap();
            let foreign=fixture::create_corporation(&db,ids[3].character,station).await.unwrap();
            let key=ACCOUNT_CASH+1;
            let balance=if freelance {"1000000000"}else{"1000"};
            db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES ($1,$2,$3::text::numeric)",&[&corporation,&key,&balance]).await.unwrap();
            (ids,corporation,foreign,key)
        };
        let mut pilots = Vec::new();
        for (index, ids) in ids.into_iter().enumerate() {
            let corp = if index == 3 { foreign_corporation } else { corporation };
            let roles = if index == 0 || index == 3 { ROLE_DIRECTOR } else { 0 };
            fixture::assign_corporation(&db, ids.character, corp, roles).await.unwrap();
            let station=if index==2{selected.map_or(station,|(_,station,_)|station)}else{station};
            let ship=if index==2{if let Some((_,_,kind))=selected{
                let ship=infinity_storage::dao::items::creation::rookie_ship(&db,kind,ids.character,station,infinity_core::consts::FLAG_HANGAR).await.unwrap();
                infinity_storage::dao::items::ship_assembly::begin_new(&db,&[ship]).await.unwrap();
                infinity_storage::dao::characters::selection::set_ship(&db,ids.character,ship).await.unwrap();
                Some(ship)
            }else{None}}else{None};
            if selected.is_some(){
                let location=sde.map.system(system).unwrap();
                assert_eq!(sde.map.station(station).unwrap().solar_system_id,Some(system));
                db.execute("UPDATE game.characters SET solar_system_id=$2,constellation_id=$3,region_id=$4 WHERE character_id=$1",
                    &[&ids.character,&system,&location.constellation_id,&location.region_id]).await.unwrap();
            }
            db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&ids.character, &station]).await.unwrap();
            let (mut client, peer) = tests::client(db.clone(), ids.character).await;
            client.world = world.clone();
            client.session.apply(vec![("userid", Value::Int(ids.account)), ("charid", Value::Int(ids.character)),
                ("corpid", Value::Int(corp)), ("corprole", Value::Int(roles)),
                ("stationid", Value::Int(station)), ("solarsystemid2", Value::Int(system))]);
            if selected.is_some(){
                let location=sde.map.system(system).unwrap();
                client.session.apply(vec![("solarsystemid",Value::None),
                    ("constellationid",Value::Int(location.constellation_id.unwrap())),("regionid",Value::Int(location.region_id.unwrap()))]);
                if let Some(ship)=ship{client.session.apply(vec![("shipid",Value::Int(ship))]);}
            }
            let (notify, notifications) = tokio::sync::mpsc::unbounded_channel();
            client.notify_tx = notify.clone();
            world.register_pilot(ids.character, notify);
            world.set_online_session(ids.character, infinity_core::session::OnlineSession::from_session(&client.session));
            crate::services::crimewatch::safety::prime(&db,ids.character).await.unwrap();
            pilots.push(Pilot { ids, client, _peer:peer, application:[u8::try_from(index + 1).unwrap(); 16], notifications });
        }
        let args = [Value::Int(i64::from(funding_key))];
        let kwargs = Value::Dict(vec![]);
        let call = infinity_service::call::Call { request:None, service:"corpRegistry", method:"SetAccountKey",
            args:&args, kwargs:&kwargs, bound:false, bind_params:None };
        assert_eq!(crate::services::dispatch(&mut pilots[0].client, &call).await.unwrap(), Value::None);
        assert_eq!(world.online_session(pilots[0].ids.character).unwrap().corp_account_key, Some(funding_key));
        let office=if let Some(retained)=&retained{retained["office"].as_i64().unwrap()}else{
            let office=infinity_storage::dao::items::creation::rookie_ship(&db,
                infinity_core::consts::TYPE_OFFICE,corporation,station,infinity_core::consts::FLAG_HANGAR).await.unwrap();
            fixture::create_office(&db,office,corporation,station).await.unwrap();office
        };
        let root = std::env::temp_dir().join(format!("corporation-projects-{}-{}", std::process::id(), crate::handshake::random_u64()));
        copy_published_scripts(std::path::Path::new(&config.lua.scripts_dir), &root);
        std::fs::create_dir_all(root.join("content/corporation_projects")).unwrap();
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("lua");
        for file in ["corporation_projects.lua", "content/corporation_projects/policy.lua", "content/corporation_projects/policy.json"] {
            std::fs::copy(source.join(file), root.join(file)).unwrap();
        }
        if freelance {
            std::fs::copy(source.join("freelance_projects.lua"),root.join("freelance_projects.lua")).unwrap();
            copy_published_scripts(&source.join("content/freelance_projects"),&root.join("content/freelance_projects"));
        }
        if retained.is_some()&&!freelance{
            let entry=root.join("corporation_projects.lua");
            let source=std::fs::read_to_string(&entry).unwrap().replace("content_version = \"1\"","content_version = \"2\"");
            std::fs::write(entry,source).unwrap();
            let data=root.join("content/corporation_projects/policy.json");
            let mut policy:serde_json::Value=serde_json::from_slice(&std::fs::read(&data).unwrap()).unwrap();
            policy["version"]=serde_json::json!("2");
            std::fs::write(data,serde_json::to_vec(&policy).unwrap()).unwrap();
        }
        if retained.is_some()&&freelance{
            let entry=root.join("freelance_projects.lua");
            let source=std::fs::read_to_string(&entry).unwrap().replace("content_version = \"1.0.0\"","content_version = \"2.0.0\"");
            std::fs::write(entry,source).unwrap();
            let data=root.join("content/freelance_projects/data/policy.json");
            let mut policy:serde_json::Value=serde_json::from_slice(&std::fs::read(&data).unwrap()).unwrap();
            policy["version"]=serde_json::json!({"major":2,"minor":0,"patch":0});
            policy["base_fee_per_day"]["units"]=serde_json::json!(200000);
            policy["broadcasting_fee_per_day_per_location"]["units"]=serde_json::json!(20000);
            policy["default_max_entries"]=serde_json::json!(2);
            std::fs::write(data,serde_json::to_vec(&policy).unwrap()).unwrap();
        }
        config.lua.enabled = true;
        config.lua.scripts_dir = root.to_string_lossy().into_owned();
        fixture::start_content_host(&config, &db, &sde, &world).await;
        let gateway = Gateway::new(db.clone(), world, Arc::new(config));
        let streams = pilots.iter().map(|pilot| crate::gateway::tests::notice_stream(&gateway.world,
            pilot.application, pilot.ids.character, 256)).collect();
        Self { db, gateway, pilots, streams, corporation, foreign_corporation, station, office, funding_key, root, freelance }
    }
    pub(super) fn actor(&self, pilot: usize) -> i64 { self.pilots[pilot].ids.character }
    pub(super) fn retain_for_restart(self,path:&std::path::Path,project:&str,name:&str,mut server_evidence:serde_json::Value){
        // Only durable retention may supply v1 in the next process.
        std::fs::remove_dir_all(self.root).unwrap();
        server_evidence["outcome"]["old_deployment_removed"]=serde_json::json!(true);
        let manifest=serde_json::json!({"pilots":self.pilots.iter().map(|pilot|serde_json::json!({
            "account":pilot.ids.account,"character":pilot.ids.character})).collect::<Vec<_>>(),
            "corporation":self.corporation,"foreign_corporation":self.foreign_corporation,"station":self.station,
            "office":self.office,"funding_key":self.funding_key,"project":project,"name":name,"server_evidence":server_evidence});
        let bytes=serde_json::to_vec(&manifest).unwrap();
        let archive=std::env::var_os(if self.freelance {"FREELANCE_PROJECTS_CAPTURE_DIR"}else{"CORPORATION_PROJECTS_CAPTURE_DIR"}).map(std::path::PathBuf::from).map(|directory|directory.join("restart-seed.manifest.json"));
        for destination in std::iter::once(path).chain(archive.as_deref()){
            let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(destination).unwrap();
            std::io::Write::write_all(&mut file,&bytes).unwrap();
        }
    }
    pub(super) async fn cleanup(self) {
        super::governance::cleanup_corporation_votes(&self).await;
        for pilot in &self.pilots { self.gateway.world.unregister_pilot_generation(pilot.ids.character, None); }
        let project_ids: Vec<String> = self.db.query("SELECT project_id::text AS project_id FROM game.corporation_projects WHERE corporation_id=$1",
            &[&self.corporation]).await.unwrap().into_iter().map(|row| row.get("project_id")).collect();
        let delivery_ids=self.db.query("SELECT delivery_id::text AS delivery_id FROM game.freelance_project_deliveries WHERE character_id=ANY($1)",
            &[&self.pilots.iter().map(|pilot|pilot.ids.character).collect::<Vec<_>>()]).await.unwrap();
        for row in delivery_ids {
            let id:String=row.get("delivery_id");
            crate::scheduler::cancel(&self.db,&format!("freelance_projects.delivery:{id}")).await.unwrap();
        }
        for id in &project_ids {
            for kind in ["corporation-projects.expire","corporation-projects.finalize"] {
                crate::scheduler::cancel(&self.db,&format!("{kind}:{id}")).await.unwrap();
            }
        }
        let actors: Vec<_> = self.pilots.iter().map(|pilot| pilot.ids.character).collect();
        self.db.transaction(|tx,_: &mut ()| {
            let project_ids = project_ids.clone();
            let actors = actors.clone();
            Box::pin(async move {
                tx.execute("DELETE FROM game.progress_deliveries WHERE event_id IN (SELECT event_id FROM game.progress_events WHERE subject_character_id=ANY($1))", &[&actors]).await?;
                tx.execute("DELETE FROM game.progress_events WHERE subject_character_id=ANY($1)", &[&actors]).await?;
                tx.execute("DELETE FROM game.character_mining_ledger WHERE character_id=ANY($1)", &[&actors]).await?;
                for table in ["freelance_project_deliveries","freelance_project_intervals","freelance_project_participation",
                    "freelance_project_broadcasts","freelance_projects","corporation_project_entitlements","corporation_project_receipts",
                    "corporation_project_participants","corporation_project_pools","corporation_projects"] {
                    tx.execute(&format!("DELETE FROM game.{table} WHERE project_id=ANY(SELECT unnest($1::text[])::uuid)"),&[&project_ids]).await?;
                }
                Ok::<_,infinity_storage::Error>(())
            })
        },|(),()|async {Ok(())}).await.unwrap();
        let members: Vec<_> = self.pilots[..3].iter().map(|pilot| pilot.ids.character).collect();
        fixture::cleanup_corporation(&self.db, self.corporation, &members, self.office).await.unwrap();
        fixture::cleanup_corporation(&self.db, self.foreign_corporation, &[self.pilots[3].ids.character], 0).await.unwrap();
        for pilot in self.pilots { fixture::cleanup(&self.db, pilot.ids).await.unwrap(); }
        std::fs::remove_dir_all(self.root).unwrap();
    }
}
