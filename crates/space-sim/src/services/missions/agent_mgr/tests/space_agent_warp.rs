//! Real agent-manager root dispatch and persistent World scene scenarios.
//! Static expectations precede the first RPC; generated scene coordinates are
//! compared relationally, never promoted from a reply into a golden fixture.
use super::*;
use crate::services::tests::fixture::{self, ShipFixture, ShipLocation};
use infinity_storage::dao::space_agents::{self as locations, Location, SceneKey};
use serde_json::{json, Value as Json};
use std::sync::Arc;

mod capture;
mod rig;
mod plans;
use capture::Capture;
use rig::Rig;

const PREFIX: &str = "services::missions::agent_mgr::tests::space_agent_warp";

#[tokio::test]
#[ignore = "requires dedicated SDE database; run this exact in its own process"]
async fn space_agent_scene_converges_and_cold_reloads() {
    let mut rig = Rig::new().await;
    let (mut journal_rig,journal_mission)=rig.journal().await;
    let result = crate::tests::catch_scenario(Box::pin(async {
        let (a, b) = (rig.agents[0], rig.agents[1]);
        let mut capture=Capture::freeze("space_agent_scene_converges_and_cold_reloads",plans::success(&rig,&journal_rig,journal_mission));
        // Both agents are absent before this race. Their first calls must
        // converge on one committed scene even if they chose different planets.
        capture.preflight("first_warp","WarpToAgentInSpace",Some(a),&[]);
        capture.preflight("concurrent_b_warp","WarpToAgentInSpace",Some(b),&[]);
        let (left,right)=rig.clients.split_at_mut(1);
        let (ca,cb)=tokio::join!(
            rig::dispatch(&mut left[0],"WarpToAgentInSpace",Some(a),&[]),
            rig::dispatch(&mut right[0],"WarpToAgentInSpace",Some(b),&[]));
        capture.rpc_result("first_warp","WarpToAgentInSpace",Some(a),&[],&ca,rig.ships[0].account);
        capture.rpc_result("concurrent_b_warp","WarpToAgentInSpace",Some(b),&[],&cb,rig.ships[1].account);
        assert_eq!(ca.unwrap(),Value::None);assert_eq!(cb.unwrap(),Value::None);
        let first=rig.location(a).await;
        capture.state("first",rig.observed(&first).await);
        assert_eq!(capture.rpc(&mut rig.clients[0],"repeat_warp","WarpToAgentInSpace",Some(a),vec![]).await.unwrap(),Value::None);
        let repeat=rig.location(a).await;
        assert_eq!((repeat.item_id,repeat.pos),(first.item_id,first.pos));
        capture.state("repeat",rig.observed(&repeat).await);
        capture.preflight("concurrent_a_warp","WarpToAgentInSpace",Some(a),&[]);
        capture.preflight("concurrent_same_agent","WarpToAgentInSpace",Some(a),&[]);
        let (left,right)=rig.clients.split_at_mut(1);
        let (ca,cb)=tokio::join!(
            rig::dispatch(&mut left[0],"WarpToAgentInSpace",Some(a),&[]),
            rig::dispatch(&mut right[0],"WarpToAgentInSpace",Some(a),&[]));
        capture.rpc_result("concurrent_a_warp","WarpToAgentInSpace",Some(a),&[],&ca,rig.ships[0].account);
        capture.rpc_result("concurrent_same_agent","WarpToAgentInSpace",Some(a),&[],&cb,rig.ships[1].account);
        assert_eq!(ca.unwrap(),Value::None);assert_eq!(cb.unwrap(),Value::None);
        let second = rig.location(b).await;
        assert_ne!(first.item_id, second.item_id); assert_ne!(first.pos, second.pos);
        let same = rig.location(a).await;
        assert_eq!((same.item_id, same.pos), (first.item_id, first.pos));
        capture.state("concurrent_a", rig.observed(&same).await);
        capture.state("concurrent_b", rig.observed(&second).await);
        let scene = locations::scene(&rig.db, rig.scene).await.unwrap().unwrap();
        let anchor_a=rig.reconstructed_anchor(&first,scene.pos).await;
        let anchor_b=rig.reconstructed_anchor(&second,scene.pos).await;
        assert!(crate::space::dist(anchor_a,anchor_b)<0.01);
        capture.state("scene",json!({"agent_a":first.agent_id,"agent_b":second.agent_id,
            "anchor_a":scene.pos,"anchor_b":scene.pos,"reconstructed_anchor_a":anchor_a,"reconstructed_anchor_b":anchor_b,
            "pos_a":first.pos,"pos_b":second.pos}));
        let wrap=capture.rpc(&mut rig.clients[0],"wrapper","GetAgentLocationWrap",Some(a),vec![]).await.unwrap();
        let expected = Value::dict([("locationID",Value::Int(rig.system)),("locationType",Value::str("agenthomebase")),
            ("solarsystemID",Value::Int(rig.system)),("typeID",Value::Int(i64::from(TYPE_SOLAR_SYSTEM))),
            ("coords",Value::tuple(first.pos.map(Value::Float))),("agentID",Value::Int(a)),
            ("shipTypeID",Value::Int(i64::from(rig.sde.agents_in_space.get(a).unwrap().type_id)))]);
        assert_eq!(wrap, expected);
        assert_eq!(capture.rpc(&mut rig.clients[0],"system","GetSolarSystemOfAgent",None,vec![Value::Int(a)]).await.unwrap(),Value::Int(rig.system));
        assert_eq!(capture.rpc(&mut rig.clients[0], "homebase", "WarpToLocation", Some(a),
            vec![Value::str("agenthomebase"),Value::Int(0),Value::Float(0.0),Value::Bool(false)]).await.unwrap(),Value::None);
        assert_eq!(rig.location(a).await.pos, first.pos);
        let events=rig.drain(&mut capture).await;
        let ship=rig.world.ball(rig.system,rig.ships[0].ship).await.unwrap();
        let stand_off=crate::space::system::warp::ordinary_warp_standoff(
            Some(f64::from(rig.world.ball(rig.system,first.item_id).await.unwrap().radius)),f64::from(ship.radius),0.0);
        let commands:Vec<_>=events.iter().filter_map(|event|{
            let call=event.items()?.get(1)?.items()?;
            (call.first()?.as_text()?.as_ref()=="WarpTo").then(||call.get(1)?.items()).flatten()
        }).collect();
        let command=commands.iter().find(|args|args.first().and_then(Value::as_int)==Some(ship.id)).expect("real ordinary WarpTo Destiny command");
        assert_eq!(&command[1..4],&first.pos.map(Value::Float));
        assert_eq!(command[4],Value::Float(stand_off),"agent warp must include ordinary object/hull clearance");
        capture.state("warp",json!({"mode":ship.mode,"goto":ship.goto,"target":first.pos,"ship_pos":ship.pos,"stand_off":stand_off}));
        // A distinct, cold World reads the same committed locations through
        // production system loading, without seeding any ball or location.
        let cold = crate::space::World::new(rig.db.clone(),rig.sde.clone(),0);
        assert!(cold.with(rig.system, |_| ()).await.is_none());
        cold.system(rig.system).await.unwrap();
        for loc in [&first,&second] {
            let ball = cold.ball(rig.system,loc.item_id).await.unwrap();
            assert_eq!(ball.type_id,rig.sde.agents_in_space.get(loc.agent_id).unwrap().type_id);
            assert_eq!(ball.pos,loc.pos);
        }
        let ball = cold.ball(rig.system,first.item_id).await.unwrap();
        let mut observed = rig.observed(&first).await;
        observed["item_id"]=json!(ball.id); observed["type_id"]=json!(ball.type_id); observed["pos"]=json!(ball.pos);
        observed["owner_id"]=json!(ball.owner_id);observed["radius"]=json!(ball.radius);
        capture.state("cold",observed);
        let ja=journal_rig.agents[0];
        capture.rpc(&mut journal_rig.clients[0],"journal_request","DoAction",Some(ja),
            vec![Value::Int(ACT_REQUEST)]).await.unwrap();
        let offered=mission_with(&journal_rig.clients[0],ja).await.unwrap().expect("real root ACT_REQUEST offer");
        assert_eq!(offered.mission_id,journal_mission);assert_eq!(offered.state,STATE_OFFERED);
        // Real journal dispatch ensures the persistent homebase and scene ball.
        let journal=capture.rpc(&mut journal_rig.clients[0],"journal","GetMyJournalDetails",Some(ja),vec![]).await.unwrap();
        let location=journal_rig.location(ja).await;
        capture.state("journal_first",journal_rig.observed(&location).await);
        let rows=journal.items().unwrap()[0].items().unwrap();
        assert_eq!(rows.len(),1);assert_eq!(rows[0].items().unwrap()[4],Value::Int(ja));
        let row=rows[0].items().unwrap();assert_eq!(row.len(),10);
        let bookmarks=row[6].items().unwrap();assert_eq!(bookmarks.len(),1);
        let bookmark=infinity_service::values::keyval([
            ("agentID",Value::Int(ja)),("locationType",Value::str("agenthomebase")),("locationNumber",Value::Int(0)),
            ("hint",Value::str("UI/Agents/Bookmarks/AgentBase")),("locationID",Value::Int(journal_rig.system)),
            ("itemID",Value::Int(location.item_id)),("typeID",Value::Int(i64::from(journal_rig.sde.agents_in_space.get(ja).unwrap().type_id))),
            ("x",Value::Float(location.pos[0])),("y",Value::Float(location.pos[1])),("z",Value::Float(location.pos[2])),
            ("solarsystemID",Value::Int(journal_rig.system))]);
        assert_eq!(bookmarks[0],bookmark,"root journal must identify the committed scene entity");
        let wrapper=capture.rpc(&mut journal_rig.clients[0],"journal_wrapper","GetAgentLocationWrap",Some(ja),vec![]).await.unwrap();
        let coords=match &wrapper {Value::Dict(fields)=>fields.iter().find(|(k,_)|k.as_text().as_deref()==Some("coords")).unwrap().1.clone(),_=>panic!("location dict")};
        assert_eq!(coords,Value::tuple(location.pos.map(Value::Float)));
        assert_eq!(capture.rpc(&mut journal_rig.clients[0],"journal_system","GetSolarSystemOfAgent",None,vec![Value::Int(ja)]).await.unwrap(),Value::Int(journal_rig.system));
        capture.rpc(&mut journal_rig.clients[0],"journal_homebase","WarpToLocation",Some(ja),
            vec![Value::str("agenthomebase"),Value::Int(0),Value::Float(0.0),Value::Bool(false)]).await.unwrap();
        journal_rig.drain(&mut capture).await;
        for client in &mut rig.clients {capture.client_notifications(client);}
        for client in &mut journal_rig.clients {capture.client_notifications(client);}
        capture.state("cleanup_keys",json!({"scene":rig.cleanup_keys(),"journal":journal_rig.cleanup_keys()}));
        capture.finish();
    })).await;
    rig.cleanup().await;
    journal_rig.cleanup().await;
    if let Err(panic)=result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated SDE database; run this exact in its own process"]
async fn space_agent_navigation_refuses_invalid_principals() {
    let mut rig=Rig::guards().await;
    let mut scrambler=None;
    let result=crate::tests::catch_scenario(Box::pin(async {
        let station=plans::station(&rig);
        let mut capture=Capture::freeze("space_agent_navigation_refuses_invalid_principals",plans::guards(&rig));
        let a=rig.agents[0];
        let before=rig.clients[0].world.ball(rig.system,rig.ships[0].ship).await.unwrap();
        for (id,bound,updates) in [
            ("unbound",None,vec![]),("unknown",Some(i64::MAX),vec![]),("station",Some(station),vec![]),
            ("docked",Some(a),vec![("stationid",Value::Int(agents()[&station].station_id))]),
            ("missing_ship",Some(a),vec![("shipid",Value::None)]),
            ("cross_system",Some(a),vec![("solarsystemid",Value::Int(rig.other_system))]),
        ] {
            let saved=rig.clients[0].session.attributes().map(|(k,v)|(k.to_owned(),v.clone())).collect::<Vec<_>>();
            rig.clients[0].session.apply(updates);
            capture.rpc(&mut rig.clients[0],id,"WarpToAgentInSpace",bound,vec![]).await.expect_err("frozen principal refusal");
            let restore=saved.iter().map(|(k,v)|(k.as_str(),v.clone())).chain([("stationid",Value::None)]).collect();
            rig.clients[0].session.apply(restore);
        }
        let after=rig.world.ball(rig.system,rig.ships[0].ship).await.unwrap();
        assert_eq!((before.mode,before.goto,before.pos),(after.mode,after.goto,after.pos));
        for id in rig.agents { assert!(locations::get(&rig.db,id).await.unwrap().is_none()); }
        capture.rpc(&mut rig.clients[0],"station_wrapper","GetAgentLocationWrap",Some(station),vec![]).await.unwrap();
        scrambler=Some(rig.scrambler().await);
        rig.activate_scrambler(scrambler.as_mut().unwrap()).await;
        assert!(!crate::services::crimewatch::concord_pursuit(scrambler.as_ref().unwrap().fixture.character));
        let before=rig.world.ball(rig.system,rig.ships[0].ship).await.unwrap();
        capture.rpc(&mut rig.clients[0],"scrambled","WarpToAgentInSpace",Some(a),vec![]).await.expect_err("frozen scramble refusal");
        let after=rig.world.ball(rig.system,rig.ships[0].ship).await.unwrap();
        assert_eq!((before.mode,before.goto),(after.mode,after.goto),"scramble must prevent warp submission");
        rig.drain(&mut capture).await;
        for client in &mut rig.clients {capture.client_notifications(client);}
        if let Some(source)=scrambler.as_mut(){capture.client_notifications(&mut source.client);}
        capture.state("cleanup_keys",json!({"scene":rig.cleanup_keys(),"scrambler":scrambler.as_ref().map(|s|
            json!({"account":s.fixture.account,"character":s.fixture.character,"ship":s.fixture.ship,"module":s.module,
                "progress_subjects":[s.fixture.character,rig.ships[0].character],"concord_expected":false}))}));
        capture.finish();
    })).await;
    if let Some(source)=scrambler {
        crate::services::crimewatch::control::clear(&rig.db,&rig.world,source.fixture.character).await.unwrap();
        crate::services::crimewatch::control::clear(&rig.db,&rig.world,rig.ships[0].character).await.unwrap();
        crate::services::effects::tests::fixture::teardown(&rig.db,source).await;
    }
    rig.cleanup().await;
    if let Err(panic)=result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated SDE database; run this exact in its own process"]
async fn career_completion_returns_strict_false_dictionary() {
    let mut rig=Rig::new().await;
    let result=crate::tests::catch_scenario(Box::pin(async {
        let mut capture=Capture::freeze("career_completion_returns_strict_false_dictionary",plans::career(&rig));
        let ids=[rig.agents[0],rig.agents[1],i64::MAX];
        for (id,sequence) in plans::career_sequences(ids) {
            let reply=capture.rpc(&mut rig.clients[0],id,"GetCompletedCareerAgentIDs",None,vec![sequence]).await.unwrap();
            let Value::Dict(pairs)=&reply else { panic!("career reply must be a dictionary") };
            assert_eq!(pairs.len(),ids.len());
            for key in ids { assert!(pairs.iter().any(|(k,v)|k==&Value::Int(key)&&v==&Value::Bool(false))); }
            assert_eq!(marshal::loads(&marshal::dumps(&reply)).unwrap(),reply);
        }
        for (index,args) in plans::invalid_career(ids).into_iter().enumerate() {
            capture.rpc(&mut rig.clients[0],&format!("invalid_{index}"),"GetCompletedCareerAgentIDs",None,args).await.expect_err("frozen argument refusal");
        }
        rig.clients[0].session.apply(vec![("charid",Value::None)]);
        capture.rpc(&mut rig.clients[0],"unauthenticated","GetCompletedCareerAgentIDs",None,
            vec![Value::List(ids.map(Value::Int).to_vec())]).await.expect_err("frozen authentication refusal");
        capture.state("cleanup_keys",rig.cleanup_keys());
        capture.finish();
    })).await;
    rig.cleanup().await;
    if let Err(panic)=result { std::panic::resume_unwind(panic); }
}

