//! Current-pilot authority and both directions of safe-logoff exclusion.
//! Uses an actual selected space session and an actual docked fixture session;
//! no malformed database state or fabricated client transport is installed.
use super::*;

pub(super) async fn scenario() {
    let rig=Box::pin(Rig::new()).await;
    let station=rig.sde.map.stations().find(|s|s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap();
    let docked=fixture::create_ship(&rig.db,infinity_core::consts::TYPE_CAPSULE,
        fixture::ShipLocation::Docked { station:station.station_id },&[]).await.unwrap();
    let result=crate::tests::catch_scenario(Box::pin(async {
        selection::set_ship(&rig.db,docked.character,docked.ship).await.unwrap();
        let (sys,con,reg)=(station.solar_system_id.unwrap(),
            station.constellation_id.unwrap(),station.region_id.unwrap());
        assert_eq!(locations::location(&rig.db,docked.character,sys,con,reg).await.unwrap(),1);
        assert!(locations::set_medical_destination(&rig.db,docked.character,docked.ship,None,
            sys,docked.ship,Some(station.station_id),sys,con,reg).await.unwrap());
        let mut peer=rig.login(0).await;
        let mut other=Peer::connect(&rig.db,&rig.sde,&rig.world,&rig.cfg,&docked,999).await;
        let ship=rig.ships[0].ship;
        let foreign=rig.ships[1].ship;
        let now=rig.world.with(rig.system,|s|s.safe_logoff_sim_time()).await.unwrap();
        let safe_bounds=[now+infinity_core::time::filetime_ticks_from_seconds(30),
            now+infinity_core::time::filetime_ticks_from_seconds(90)];
        let mut plan=Plan::new();
        plan.refusal("unselected",other.account,"SelfDestruct",json!([docked.ship]),WRONG_SHIP);
        plan.refusal("docked",other.account,"SelfDestruct",json!([docked.ship]),WRONG_SHIP);
        plan.refusal("foreign",peer.account,"SelfDestruct",json!([foreign]),WRONG_SHIP);
        plan.refusal("wrong-abort",peer.account,"AbortSelfDestruct",json!([foreign]),WRONG_SHIP);
        plan.refusal("not-counting",peer.account,"AbortSelfDestruct",json!([ship]),infinity_core::messages::self_destruct::NOT_COUNTING);
        plan.call("safe-start",peer.account,"SafeLogoff",json!([]));
        plan.started(peer.account,1,safe_bounds);
        plan.notice(peer.account,2,"OnSafeLogoffAborted",json!(["UI/Inflight/SafeLogoff/AbortShipNotInSpace"]));
        start_plan(&mut plan,"start",&peer,ship,100,&bounds(&rig).await,&rig).await;
        plan.refusal("duplicate",peer.account,"SelfDestruct",json!([ship]),infinity_core::messages::self_destruct::ALREADY_COUNTING);
        plan.call("safe-blocked",peer.account,"SafeLogoff",json!(["UI/Inflight/SafeLogoff/ConditionSelfDestruct"]));
        abort_plan(&mut plan,"abort",&peer,ship,102);
        plan.call("safe-again",peer.account,"SafeLogoff",json!([]));
        plan.started(peer.account,3,safe_bounds);
        plan.call("safe-abort",peer.account,"AbortSafeLogoff",Json::Null);
        plan.refusal("not-resident",peer.account,"SelfDestruct",json!([ship]),WRONG_SHIP);
        plan.state("refusals-preserve-assets",peer.account,json!({"own_hull_exists":true,"foreign_hull_exists":true,"docked_hull_exists":true,"no_losses":true}));
        let mut capture=Capture::freeze(POLICY,"safe_logoff",
            "client::tests::self_destruct::authority_and_safe_logoff_are_fenced",plan);
        rpc(&mut other,&mut capture,"unselected","SelfDestruct",vec![Value::Int(docked.ship)]).await;
        other.request("charUnboundMgr","SelectCharacterID",vec![Value::Int(docked.character)],1,None).await;
        rpc(&mut other,&mut capture,"docked","SelfDestruct",vec![Value::Int(docked.ship)]).await;
        for (id,method,subject) in [("foreign","SelfDestruct",foreign),("wrong-abort","AbortSelfDestruct",foreign),
            ("not-counting","AbortSelfDestruct",ship)] {
            rpc(&mut peer,&mut capture,id,method,vec![Value::Int(subject)]).await;
        }
        rpc(&mut peer,&mut capture,"safe-start","SafeLogoff",vec![]).await;
        until(&mut peer,&mut capture,"notice-1","notification").await;
        tokio::time::timeout(ABORT_ACTION_WINDOW,Box::pin(async {
            rpc(&mut peer,&mut capture,"start","SelfDestruct",vec![Value::Int(ship)]).await;
            for index in [2,100,101] { until(&mut peer,&mut capture,&format!("notice-{index}"),"notification").await; }
            rpc(&mut peer,&mut capture,"duplicate","SelfDestruct",vec![Value::Int(ship)]).await;
            rpc(&mut peer,&mut capture,"safe-blocked","SafeLogoff",vec![]).await;
            advance(&rig,ABORT_ADVANCE_SECONDS).await;
            rpc(&mut peer,&mut capture,"abort","AbortSelfDestruct",vec![Value::Int(ship)]).await;
            for index in [102,103] { until(&mut peer,&mut capture,&format!("notice-{index}"),"notification").await; }
        })).await.expect("start/17 simulated seconds/abort exceeded independent wall-clock budget");
        rpc(&mut peer,&mut capture,"safe-again","SafeLogoff",vec![]).await;
        until(&mut peer,&mut capture,"notice-3","notification").await;
        rpc(&mut peer,&mut capture,"safe-abort","AbortSafeLogoff",vec![]).await;
        advance(&rig,COUNTDOWN+2).await;
        assert!(current_ship_exists(&rig,0,ship).await);
        assert!(rig.world.online_session(rig.ships[0].character).is_some());
        rig.world.remove_ball(rig.system,ship).await;
        rpc(&mut peer,&mut capture,"not-resident","SelfDestruct",vec![Value::Int(ship)]).await;
        capture.state("refusals-preserve-assets",peer.account,json!({
            "own_hull_exists":inventory::type_id(&rig.db,ship).await.unwrap().is_some(),
            "foreign_hull_exists":inventory::type_id(&rig.db,foreign).await.unwrap().is_some(),
            "docked_hull_exists":inventory::type_id(&rig.db,docked.ship).await.unwrap().is_some(),
            "no_losses":!killmails::victim_exists(&rig.db,ship).await.unwrap()
                && !killmails::victim_exists(&rig.db,foreign).await.unwrap()
                && !killmails::victim_exists(&rig.db,docked.ship).await.unwrap()}));
        capture.finish();
        peer.close().await;
        other.close().await;
    })).await;
    fixture::cleanup_ship(&rig.db,None,docked).await.unwrap();
    rig.cleanup().await;
    resume(result);
}
