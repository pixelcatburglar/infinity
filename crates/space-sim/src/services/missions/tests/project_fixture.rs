//! Basic mission LP from operator policy, real encounter deaths and a real hand-in.
//! Initial locations are selected before characters or live sessions are created.
use super::{mechanics,Client,Agent};
use infinity_service::call::Call;
use infinity_social::missions::protocol::{ACT_REQUEST,ACT_ACCEPT,ACT_COMPLETE,AGENT_TYPE_BASIC};
use marshal::Value;

pub(in crate::services) struct LoyaltyMission {
    pub(in crate::services) expected:u64,
    pub(in crate::services) issuer:i64,
    pub(in crate::services) npcs:Vec<i64>,
    mission:infinity_social::missions::Mission,
    hand_in:Agent,
}
fn candidate(sde:&infinity_sde::Sde,system:i64,station:Option<i64>)->Option<Agent>{
    super::agents().values().filter(|agent|{
        agent.type_id==AGENT_TYPE_BASIC&&agent.level==1
            &&agent.corp_id!=infinity_core::consts::CORP_HERALDRY
            &&agent.system_id==system&&station.is_none_or(|station|station==agent.station_id)
            &&sde.map.station(agent.station_id).is_some_and(|row|row.solar_system_id==Some(system))
            &&!sde.missions.steps().any(|step|step.agent==agent.id)
    }).min_by_key(|agent|agent.id).copied()
}
async fn invoke(client:&mut Client,agent:&Agent,method:&str,args:&[Value]){
    let kwargs=Value::Dict(vec![]);let bind=Value::Int(agent.id);
    let call=Call{request:None,service:"agentMgr",method,args,kwargs:&kwargs,bound:true,bind_params:Some(&bind)};
    super::dispatch(client,&call).await.unwrap().unwrap();
}
impl LoyaltyMission {
    pub(in crate::services) fn locations(sde:&infinity_sde::Sde)->(i64,i64){
        assert!(infinity_config::game().missions.rewards[0].lp>0,"the operator must configure positive basic level-one LP");
        sde.map.stations().filter_map(|station|{
            let facility=infinity_economy::industry::Facility::from_station(sde,station)?;
            if !facility.activities().contains(&infinity_sde::industry::MANUFACTURING){return None;}
            let agent=candidate(sde,station.solar_system_id?,None)?;
            Some((station.station_id,agent.station_id))
        }).next().expect("a real manufacturing system with a non-arc basic level-one agent")
    }
    pub(in crate::services) async fn prepare(client:&mut Client)->Self{
        let station=client.session.int("stationid").expect("the mission hull must initially be docked");
        let system=client.session.int("solarsystemid2").unwrap();
        let agent=candidate(&client.sde,system,Some(station)).unwrap();
        let actor=client.session.int("charid").unwrap();let at=infinity_core::time::filetime_now();
        let fit=crate::services::fit::Fit::load_character_at(&client.db,client.sde.clone(),actor,at).await.unwrap();
        let reward=&infinity_config::game().missions.rewards[0];
        let(_,expected)=infinity_social::missions::mechanics::reward_quote(&fit.dogma,agent.division_id,(reward.isk,reward.lp)).unwrap();
        assert!(expected>0);
        let untaxed=client.db.query_one("SELECT lp_tax_rate=0 AS untaxed FROM game.corporations WHERE corporation_id=$1",
            &[&client.session.int("corpid").unwrap()]).await.unwrap().get::<_,bool>("untaxed");
        assert!(untaxed,"the independently authored net LP input assumes the fixture's zero LP tax");
        invoke(client,&agent,"DoAction",&[Value::Int(ACT_REQUEST)]).await;
        invoke(client,&agent,"DoAction",&[Value::Int(ACT_ACCEPT)]).await;
        let mission=mechanics::mission_with(client,agent.id).await.unwrap().unwrap();
        assert_eq!(mission.reward_lp,expected,"the offer must freeze the independent operator/Fit quote");
        assert_eq!(mission.kind,infinity_social::missions::Kind::Kill);
        assert!(!mechanics::ready(client,&mission,&agent).await.unwrap());
        let kwargs=Value::Dict(vec![]);
        let call=Call{request:None,service:"ship",method:"Undock",args:&[],kwargs:&kwargs,bound:true,bind_params:None};
        crate::services::dispatch(client,&call).await.unwrap();
        assert_eq!(client.session.int("solarsystemid"),Some(system));
        invoke(client,&agent,"WarpToLocation",&[Value::str("dungeon"),Value::Int(0),Value::Float(0.0),Value::Bool(false)]).await;
        let ship=client.session.int("shipid").unwrap();let point=mission.pos;
        tokio::time::timeout(std::time::Duration::from_secs(120),async{
            loop{
                let arrived=client.world.with(system,move|s|s.ball(ship).is_some_and(|ball|
                    ball.mode!=crate::space::MODE_WARP&&crate::space::dist(ball.position_at(s.now_ms()),point)<100_000.0)).await.unwrap();
                if arrived{break;}
                assert!(client.world.after(system,100).await);
            }
        }).await.expect("the actual mission warp must arrive");
        let npcs=super::sites::project_fixture::encounter_npcs(actor,agent.id);
        assert!(!npcs.is_empty(),"an empty or force-cleared group is not a natural kill objective");
        assert!(!mechanics::ready(client,&mission,&agent).await.unwrap());
        Self{expected:u64::try_from(expected).unwrap(),issuer:agent.corp_id,npcs,mission,hand_in:agent}
    }
    pub(in crate::services) async fn dock_ready(&self,client:&mut Client){
        assert!(super::sites::objective_done(client,&self.mission).await,"the real NPC deaths must clear the original group");
        assert!(mechanics::ready(client,&self.mission,&self.hand_in).await.unwrap());
        invoke(client,&self.hand_in,"WarpToLocation",&[Value::str("agenthomebase"),Value::Int(0),Value::Float(0.0),Value::Bool(false)]).await;
        let system=self.mission.system_id;let station=self.hand_in.station_id;let ship=client.session.int("shipid").unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(120),async{
            loop{
                let arrived=client.world.with(system,move|s|s.ball(ship).zip(s.ball(station)).is_some_and(|(ball,destination)|
                    ball.mode!=crate::space::MODE_WARP&&crate::space::dist(ball.position_at(s.now_ms()),destination.position_at(s.now_ms()))
                        -f64::from(ball.radius)-f64::from(destination.radius)<=2500.0)).await.unwrap();
                if arrived{break;}
                assert!(client.world.after(system,100).await);
            }
        }).await.expect("the actual return warp must reach docking range");
        let args=[Value::Int(station)];let kwargs=Value::Dict(vec![]);
        let call=Call{request:None,service:"beyonce",method:"CmdDock",args:&args,kwargs:&kwargs,bound:true,bind_params:None};
        crate::services::dispatch(client,&call).await.unwrap();
        let stored=infinity_storage::dao::characters::ship::current(&client.db,client.session.int("charid").unwrap()).await.unwrap().unwrap();
        assert_eq!((stored.ship,stored.system,stored.station),(Some(ship),Some(system),Some(station)));
        assert_eq!((client.session.int("stationid"),client.session.int("solarsystemid")),(Some(station),None));
        let actor=client.session.int("charid").unwrap();
        assert!(client.world.with(system,move|s|s.pilot_ball(actor).is_none()).await.unwrap());
    }
    pub(in crate::services) async fn finish(self,client:&mut Client){
        assert_eq!(client.session.int("stationid"),Some(self.hand_in.station_id));
        assert!(mechanics::ready(client,&self.mission,&self.hand_in).await.unwrap());
        invoke(client,&self.hand_in,"DoAction",&[Value::Int(ACT_COMPLETE)]).await;
        assert!(mechanics::mission_with(client,self.hand_in.id).await.unwrap().is_none());
        assert!(mechanics::finish(client,&self.mission,&self.hand_in,None).await.is_err(),"the same actual mission cannot earn twice");
    }
}
