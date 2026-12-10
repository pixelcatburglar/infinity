//! Shared durable ship fixture and real socket/session ownership for logoff tests.
//! Uses connected_client and SessionRun, not a stand-in dispatch Client.
//! Raw frames are retained before decoding; no captured response is injected.
use super::*;
use super::super::packet_capture::{Peer, WAIT};

pub(in crate::client::tests) struct Rig {
    pub db: Db, pub sde: Arc<infinity_sde::Sde>, pub world: Arc<crate::space::World>,
    pub cfg: Arc<Config>, pub system: i64, pub ships: Vec<ShipFixture>,
    next_session: std::sync::atomic::AtomicI64,
}
impl Rig {
    pub async fn new() -> Self {
        let game=infinity_config::game::GameConfig::default();
        assert_eq!(crate::tests::init_config_with(game).safe_logoff.countdown_seconds,COUNTDOWN_SECONDS,"run this exact in its own process with the default countdown");
        let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde=crate::tests::shared_sde(&db).await;
        let world=crate::space::World::new(db.clone(),sde.clone(),0);
        let system=sde.map.systems().find(|s|s.constellation_id.is_some() && s.region_id.is_some() && sde.map.is_public_system(s.solar_system_id)).unwrap().solar_system_id;
        let range=sde.dogma.attributes_by_name("maxTargetRange").next().unwrap().attribute_id;
        let hull=sde.types.iter().find(|t|t.category_id==Some(infinity_core::consts::CATEGORY_SHIP) && t.published==Some(true)
            && t.radius.is_some_and(|radius|radius<100.0) && t.attribute(range).unwrap_or(0.0)>1000.0).unwrap().type_id;
        let mut ships=vec![];
        for offset in [0.0,1000.0] {
            let fixture=create_ship(&db,hull,ShipLocation::Space { system },&[]).await.unwrap();
            let map=sde.map.system(system).unwrap();
            assert_eq!(infinity_storage::dao::characters::ship::location(&db,fixture.character,system,
                map.constellation_id.unwrap(),map.region_id.unwrap()).await.unwrap(),1);
            infinity_storage::dao::items::ship::position(&db,fixture.ship,system,[1.0e15,offset,0.0]).await.unwrap();
            ships.push(fixture);
        }
        Self { db,sde,world,cfg:Arc::new(Config::default()),system,ships,next_session:std::sync::atomic::AtomicI64::new(1) }
    }
    pub async fn deadline_bounds(&self)->[i64;2] {
        let now=self.world.with(self.system,|s|s.safe_logoff_sim_time()).await.unwrap();
        // The oracle is frozen before any action. Later starts can follow a full
        // completion or cancelled-deadline wait, so allow 90 seconds for those
        // preceding actions, independently of the tight per-start check below.
        [now+infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN_SECONDS),
            now+infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN_SECONDS+90)]
    }
    pub async fn login(&self,index:usize)->Peer {
        let fixture=&self.ships[index];
        let sid=self.next_session.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
        let mut peer=Peer::connect(&self.db,&self.sde,&self.world,&self.cfg,fixture,sid).await;
        let result=peer.request("charUnboundMgr","SelectCharacterID",vec![Value::Int(fixture.character)],1,None).await;
        assert_eq!(result.command,cmd::CALL_RSP,"real character selection refused: {result:?}");
        assert!(self.world.ball(self.system,fixture.ship).await.is_some());
        // Selection grants a real arrival cloak. Drop it through the ordinary
        // player stop command before freezing any safe-logoff expectations.
        peer.request("beyonce","CmdStop",vec![],2,None).await;
        assert!(self.world.after(self.system,1100).await);
        // michelle.InitializeRemoteBallpark binds beyonce with the solar-system ID.
        let bound=peer.request("beyonce","MachoBindObject",vec![Value::Int(self.system),Value::None],3,None).await;
        assert_eq!(bound.command,cmd::CALL_RSP,"real ballpark binding refused");
        peer
    }
    pub async fn retire_sessions(&self) {
        for fixture in &self.ships {
            let mut barrier=crate::live_sessions::register(fixture.account,true).unwrap();
            tokio::time::timeout(WAIT,barrier.wait_for_predecessor()).await.expect("session cleanup timed out"); drop(barrier);
        }
    }
    pub async fn cleanup(self) {
        self.retire_sessions().await;
        for fixture in self.ships {
            cleanup_ship(&self.db,Some(&self.world),fixture).await.unwrap();
        }
    }
}
impl Peer {
    pub async fn topic(&mut self,id:&str,method:&str,capture:&mut Capture) {
        let call_id=capture.call_id(id,self.account);
        self.request("ship",method,vec![],call_id,Some((id,capture))).await;
    }
    pub async fn start(&mut self,id:&str,rig:&Rig,capture:&mut Capture) {
        let lower=rig.world.with(rig.system,|s|s.safe_logoff_sim_time()).await.unwrap()+infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN_SECONDS);
        let count=self.notices.len()+1;
        self.topic(id,"SafeLogoff",capture).await; self.until_notices(count,capture).await;
        let upper=rig.world.with(rig.system,|s|s.safe_logoff_sim_time()).await.unwrap()+infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN_SECONDS);
        let (name,args)=self.notices.last().unwrap(); assert_eq!(name,"OnSafeLogoffTimerStarted");
        let deadline=args[0].as_int().unwrap();
        assert!((lower..=upper).contains(&deadline),"deadline not actor simulation FILETIME");
    }
    pub async fn alive(&mut self,rig:&Rig,id:&str,capture:&mut Capture) {
        self.action("charUnboundMgr","GetCohortsForUser",vec![],capture).await;
        capture.state(id,self.account,json!({"alive":true,"eof":false,"ball_present":rig.world.ball(rig.system,self.ship).await.is_some(),"presence":rig.world.online_session(self.character).is_some(),"session_current":rig.world.online_session(self.character).is_some_and(|session|session.session_id==self.sid)}));
        assert!(self.notices.iter().all(|(name,_)|name!="OnSafeLogoffActivated"));
    }
    pub async fn eof(&mut self,capture:&mut Capture) {
        tokio::time::timeout(WAIT,async { while self.read(Some(&mut *capture)).await.is_some() {} }).await.expect("completion did not close TCP");
        assert_eq!(self.notices.last().unwrap(),&("OnSafeLogoffActivated".to_owned(),vec![]));
    }
}
