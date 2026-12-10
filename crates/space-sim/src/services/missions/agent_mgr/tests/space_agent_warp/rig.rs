//! Real persisted hulls, selected Clients, and actor-owned observation channels.
//! No space-agent location is inserted or changed by fixture setup.
use super::*;
use crate::space::{SceneDelivery,World};
use infinity_storage::dao::items::loading::{load_items,ItemQuery};

pub(super) async fn dispatch(c:&mut Client,method:&str,bound:Option<i64>,args:&[Value])->CallResult {
    let kwargs=Value::Dict(vec![]);let bind=bound.map(Value::Int);
    crate::services::dispatch(c,&Call {request:None,service:if method=="CmdStop"{"beyonce"}else{"agentMgr"},method,
        args,kwargs:&kwargs,bound:bound.is_some()||method=="CmdStop",bind_params:bind.as_ref()}).await
}
pub(super) struct Rig {
    pub db:crate::db::Db,pub sde:Arc<infinity_sde::Sde>,pub world:Arc<World>,
    pub clients:Vec<Client>,peers:Vec<tokio::net::TcpStream>,pub ships:Vec<ShipFixture>,
    pub agents:[i64;2],pub system:i64,pub other_system:i64,pub scene:SceneKey,
    scene_existed:bool,rx:tokio::sync::mpsc::UnboundedReceiver<SceneDelivery>,
}
impl Rig {
    pub async fn new()->Self {
        let (db,sde)=Self::resources().await;
        Self::for_agents(db,sde,[3_018_343,3_018_345]).await
    }
    async fn resources()->(crate::db::Db,Arc<infinity_sde::Sde>) {
        crate::tests::init_config();
        let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde=crate::tests::shared_sde(&db).await;
        (db,sde)
    }
    pub async fn guards()->Self {
        let (db,sde)=Self::resources().await;
        let id=sde.map.systems().filter(|system|system.security.is_some_and(|security|security<=0.0))
            .flat_map(|system|sde.agents_in_space.in_system(system.solar_system_id))
            .filter(|a|agent(a.agent_id).is_some_and(|npc|npc.station_id<=0))
            .map(|a|a.agent_id).min().expect("stable nullsec space agent");
        Self::for_agents(db,sde,[id,id]).await
    }
    async fn for_agents(db:crate::db::Db,sde:Arc<infinity_sde::Sde>,agents:[i64;2])->Self {
        let a=*sde.agents_in_space.get(agents[0]).expect("first SDE scene agent");
        let b=*sde.agents_in_space.get(agents[1]).expect("second SDE scene agent");
        assert_eq!((a.solar_system_id,a.dungeon_id,a.spawn_point_id),(b.solar_system_id,b.dungeon_id,b.spawn_point_id));
        let scene=SceneKey {solar_system_id:a.solar_system_id,dungeon_id:a.dungeon_id,spawn_point_id:a.spawn_point_id};
        assert!(locations::list_for_system(&db,a.solar_system_id).await.unwrap().is_empty(),
            "requires clean dedicated scene; never remove another run's destinations");
        let system=scene.solar_system_id;
        let other_system=sde.map.systems().find(|s|s.solar_system_id!=system).unwrap().solar_system_id;
        let scene_existed=locations::scene(&db,scene).await.unwrap().is_some();
        let world=World::new(db.clone(),sde.clone(),0);
        let config=Arc::new(infinity_config::Config::default());
        let hull=sde.types.iter().find(|t|t.published==Some(true)&&t.category_id==Some(infinity_core::consts::CATEGORY_SHIP)
            &&t.radius.is_some_and(|r|r<100.0)).unwrap().type_id;
        let mut ships=vec![];let mut clients=vec![];let mut peers=vec![];
        for _ in 0..2 {
            let f=fixture::create_ship(&db,hull,ShipLocation::Space {system},&[]).await.unwrap();
            let map=sde.map.system(system).unwrap();
            assert_eq!(infinity_storage::dao::characters::ship::location(&db,f.character,system,map.constellation_id.unwrap(),map.region_id.unwrap()).await.unwrap(),1);
            infinity_storage::dao::items::ship::position(&db,f.ship,system,[1.0e15,0.0,ships.len() as f64*1.0e6]).await.unwrap();
            let login=crate::handshake::Login {user_id:f.account,user_name:"space-agent-fixture".into(),role:0,
                client_id:f.account,session_id:f.account,language_id:"EN".into()};
            let (_listener,peer,mut client)=crate::services::tests::connected_client(db.clone(),sde.clone(),world.clone(),config.clone(),login).await;
            let args=[Value::Int(f.character)];let kwargs=Value::Dict(vec![]);
            crate::services::dispatch(&mut client,&Call {request:None,service:"charUnboundMgr",method:"SelectCharacterID",args:&args,
                kwargs:&kwargs,bound:false,bind_params:None}).await.unwrap();
            dispatch(&mut client,"CmdStop",None,&[]).await.unwrap();
            client.outbox.clear();
            ships.push(f);clients.push(client);peers.push(peer);
        }
        assert!(world.after(system,1100).await);
        let (tx,rx)=tokio::sync::mpsc::unbounded_channel();
        world.observe(system,ships[0].account,ships[0].ship,tx).await.unwrap();
        Self {db,sde,world,clients,peers,ships,agents,system,other_system,scene,scene_existed,rx}
    }
    pub async fn journal(&self)->(Self,i32) {
        let step=self.sde.missions.steps().filter(|step|step.start
            &&self.sde.agents_in_space.get(step.agent).is_some_and(|a|a.solar_system_id!=self.system)
            &&agent(step.agent).is_some_and(|a|a.station_id<=0)
            &&self.sde.missions.get(step.mission_id).is_some_and(|m|!m.template.as_deref().unwrap_or_default().ends_with("AgentInteractionMission")))
            .min_by_key(|step|step.mission_id)
            .expect("genuine SDE epic-start space agent");
        (Self::for_agents(self.db.clone(),self.sde.clone(),[step.agent,step.agent]).await,step.mission_id)
    }
    pub fn cleanup_keys(&self)->Json {
        json!({"accounts":self.ships.iter().map(|f|f.account).collect::<Vec<_>>(),
            "characters":self.ships.iter().map(|f|f.character).collect::<Vec<_>>(),
            "ships":self.ships.iter().map(|f|f.ship).collect::<Vec<_>>(),
            "agents":self.agents,"system":self.system,"dungeon_id":self.scene.dungeon_id,
            "spawn_point_id":self.scene.spawn_point_id,"scene_existed":self.scene_existed,
            "system_security":self.sde.map.system(self.system).unwrap().security})
    }
    pub async fn location(&self,id:i64)->Location {locations::get(&self.db,id).await.unwrap().unwrap()}
    pub async fn observed(&self,loc:&Location)->Json {
        let ball=self.world.ball(self.system,loc.item_id).await.unwrap();
        let projected=self.sde.agents_in_space.get(loc.agent_id).unwrap();
        assert_eq!(ball.type_id,projected.type_id);assert_eq!(ball.pos,loc.pos);
        assert_eq!(ball.owner_id,agent(loc.agent_id).unwrap().corp_id);
        assert!(ball.pos.iter().all(|v|v.is_finite()));assert_ne!(ball.pos,[0.0;3]);
        if let Some(id)=self.sde.types.attribute(projected.type_id,infinity_sde::agents_in_space::ATTR_AGENT_ID) {
            assert_eq!(id,loc.agent_id as f64,"conversation menu must resolve the correct agent");
        }
        let inventory_present=!load_items(&self.db,ItemQuery::Id(loc.item_id)).await.unwrap().is_empty();
        assert!(!inventory_present);
        let mut nearest=None;
        for c in self.sde.map.celestials(self.system) {
            let (Some(x),Some(y),Some(z))=(c.x,c.y,c.z)else{continue;};
            let pos=[x,y,z];let radius=f64::from(self.sde.celestial_radius(c));
            let distance=crate::space::dist(loc.pos,pos);
            assert!(distance>radius,"agent is inside celestial");
            if nearest.is_none_or(|(_,_,d)|distance<d){nearest=Some((pos,radius,distance));}
        }
        let (anchor_pos,anchor_radius,_)=nearest.expect("scene celestial");
        json!({"agent_id":loc.agent_id,"item_id":ball.id,"system_id":loc.solar_system_id,"type_id":ball.type_id,
            "owner_id":ball.owner_id,"pos":ball.pos,"radius":ball.radius,"inventory_present":inventory_present,
            "anchor_pos":anchor_pos,"anchor_radius":anchor_radius})
    }
    pub async fn reconstructed_anchor(&self,loc:&Location,committed:[f64;3])->[f64;3] {
        let nearest=self.sde.map.celestials(self.system).min_by(|a,b|{
            let distance=|c:&infinity_sde::map::Celestial|crate::space::dist(committed,[c.x.unwrap(),c.y.unwrap(),c.z.unwrap()]);
            distance(a).total_cmp(&distance(b))
        }).unwrap();
        let center=[nearest.x.unwrap(),nearest.y.unwrap(),nearest.z.unwrap()];
        let delta=crate::space::sub(committed,center);
        let direction=crate::space::scale(delta,1.0/crate::space::dist(committed,center));
        let mut offset=0.0;let mut previous=0.0;
        for member in self.sde.agents_in_space.in_system(self.system).filter(|a|
            a.dungeon_id==self.scene.dungeon_id&&a.spawn_point_id==self.scene.spawn_point_id) {
            let radius=f64::from(self.sde.types.get(member.type_id).unwrap().radius.unwrap() as f32);
            if previous>0.0 {offset+=previous+radius+infinity_config::game().missions.site_distance_m;}
            if member.agent_id==loc.agent_id {break;}
            previous=radius;
        }
        let anchor=crate::space::sub(loc.pos,crate::space::scale(direction,offset));
        assert!(crate::space::dist(anchor,committed)<0.001,"all members must derive from one committed scene");
        anchor
    }
    pub async fn drain(&mut self,capture:&mut Capture)->Vec<Value> {
        assert!(self.world.after(self.system,1100).await);
        let mut events=vec![];
        while let Ok(delivery)=self.rx.try_recv() {
            match delivery {
                SceneDelivery::Destiny(batch)=>for payload in batch.payloads(false) {
                    let raw=payload.as_bytes().unwrap();
                    capture.notice("DoDestinyUpdate",raw);
                    let outer=marshal::loads(raw).unwrap();
                    let args=outer.items().unwrap()[1].items().unwrap();
                    events.extend_from_slice(args[0].items().unwrap());
                },
                SceneDelivery::Notify {event,args}=>capture.notice(event,&marshal::dumps(&Value::tuple([Value::Int(1),Value::Tuple(args)]))),
            }
        }
        events
    }
    pub async fn scrambler(&self)->crate::services::effects::tests::fixture::InSpace {
        use infinity_core::consts::dogma::EFFECT_WARP_SCRAMBLE;
        let module=self.sde.types.iter().find(|ty|ty.published==Some(true)
            &&ty.effects().iter().any(|e|e.effect_id==EFFECT_WARP_SCRAMBLE)).unwrap().type_id;
        crate::services::effects::tests::fixture::in_space(&self.db,&self.sde,module,EFFECT_WARP_SCRAMBLE,
            &[],&[],Some(self.system),Some(&self.world)).await
    }
    pub async fn activate_scrambler(&self,source:&mut crate::services::effects::tests::fixture::InSpace) {
        use infinity_core::consts::dogma::{EFFECT_WARP_SCRAMBLE,ATTR_WARP_SCRAMBLE_STATUS};
        assert!(self.sde.map.system(self.system).unwrap().security.is_some_and(|security|security<=0.0),
            "hostile-scramble fixture must not create highsec CONCORD obligations");
        let source_type=self.world.ball(self.system,source.fixture.ship).await.unwrap().type_id;
        fixture::bind_cold(&self.world,self.system,source_type,&[(source.fixture.character,source.fixture.ship)]).await;
        crate::services::crimewatch::control::set_safety(&self.db,&self.world,source.fixture.character,
            crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        let (target,attacker)=(self.ships[0].ship,source.fixture.ship);
        self.world.with(self.system,move|s|{
            let pos=s.sample_position(target).unwrap();
            let radius=f64::from(s.ball(target).unwrap().radius+s.ball(attacker).unwrap().radius);
            s.set_ball_position(attacker,[pos[0]+radius+1.0,pos[1],pos[2]],|_,_|true);
        }).await.unwrap();
        assert!(self.world.after(self.system,1100).await);
        let cx=crate::services::combat::Ctx {db:self.db.clone(),world:self.world.clone(),
            notify:source.client.notify_tx.clone(),char_id:source.fixture.character,ship_id:attacker,system_id:self.system};
        crate::services::combat::targeting_charges::add_target_ctx(&cx,target,false).await.unwrap();
        for _ in 0..300 {
            if crate::services::combat::targeting_charges::targets_of(source.fixture.character).contains(&target){break;}
            assert!(self.world.after(self.system,100).await);
        }
        assert!(crate::services::combat::targeting_charges::targets_of(source.fixture.character).contains(&target));
        let name=crate::services::effects::tests::fixture::effect_name(&self.sde,EFFECT_WARP_SCRAMBLE);
        let args=[Value::Int(source.module),Value::str(name),Value::Int(target),Value::Int(100)];
        let kwargs=Value::Dict(vec![]);
        crate::services::dispatch(&mut source.client,&Call {request:None,service:"dogmaIM",method:"Activate",
            args:&args,kwargs:&kwargs,bound:true,bind_params:None}).await.unwrap();
        let mut scrambled=false;
        for _ in 0..50 {
            let fit=crate::services::fit::Fit::load_in_space(&self.db,&self.world,self.system,self.ships[0].character,target).await.unwrap();
            if fit.dogma.value(infinity_dogma::Key::Ship,ATTR_WARP_SCRAMBLE_STATUS)>0.0 {scrambled=true;break;}
            assert!(self.world.after(self.system,100).await);
        }
        assert!(scrambled,"real hostile scramble must be fitted before navigation");
    }
    pub async fn cleanup(self) {
        self.world.unobserve_wait(self.ships[0].account).await;
        for id in self.agents {
            if let Some(loc)=locations::get(&self.db,id).await.unwrap() {
                self.world.remove_ball(self.system,loc.item_id).await;
                locations::remove_location(&self.db,id,loc.item_id).await.unwrap();
            }
        }
        if !self.scene_existed {locations::remove_scene_if_empty(&self.db,self.scene).await.unwrap();}
        drop(self.clients);drop(self.peers);
        for f in self.ships {
            self.db.execute("DELETE FROM game.agent_missions WHERE character_id=$1",&[&f.character]).await.unwrap();
            self.db.execute("DELETE FROM game.epic_arc_missions WHERE character_id=$1",&[&f.character]).await.unwrap();
            fixture::cleanup_ship(&self.db,Some(&self.world),f).await.unwrap();
        }
    }
}
