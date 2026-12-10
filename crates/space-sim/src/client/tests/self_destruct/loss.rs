//! Hull and capsule countdowns finish through the real combat/loss worker.
//! Checks durable replacement, wreck/drop accounting, current-body implants,
//! corpse creation and medical station relocation, not merely timer admission.
use super::*;
use infinity_core::consts::{CATEGORY_IMPLANT, FLAG_CARGO, FLAG_HANGAR, FLAG_IMPLANT,
    GROUP_BOOSTER, GROUP_ICE_PRODUCT, TYPE_CAPSULE, dogma::ATTR_NON_DESTRUCTIBLE};

async fn active_implant(rig: &Rig, owner: i64, kind: i32) -> i64 {
    let item=creation::rookie_ship(&rig.db,kind,owner,owner,FLAG_HANGAR).await.unwrap();
    assert!(brain::install(&rig.db,item,owner,owner,FLAG_HANGAR,FLAG_IMPLANT,1,None,None,None).await.unwrap());
    item
}
fn home_change(rig: &Rig, capsule: i64, home: infinity_social::character::home_station::Station) -> Json {
    let source=rig.sde.map.system(rig.system).unwrap();
    let mut change=json!({"shipid":[capsule,{"$integer":{"min":1,"not":capsule}}],
        "solarsystemid":[rig.system,null],"stationid":[null,home.station_id]});
    for (key,old,new) in [("solarsystemid2",rig.system,home.solar_system_id),
        ("constellationid",source.constellation_id.unwrap(),home.constellation_id),
        ("regionid",source.region_id.unwrap(),home.region_id)] {
        if old!=new { change[key]=json!([old,new]); }
    }
    change
}

pub(super) async fn scenario() {
    let mut rig=Box::pin(Rig::new()).await;
    let capsule_fixture=fixture::create_ship(&rig.db,TYPE_CAPSULE,
        fixture::ShipLocation::Space { system:rig.system },&[]).await.unwrap();
    let old=std::mem::replace(&mut rig.ships[1],capsule_fixture);
    fixture::cleanup_ship(&rig.db,None,old).await.unwrap();
    let root=std::env::temp_dir().join(format!("self-destruct-content-{}",rig.ships[0].character));
    std::fs::create_dir_all(&root).unwrap();
    let result=crate::tests::catch_scenario(Box::pin(async {
        let map=rig.sde.map.system(rig.system).unwrap();
        locations::location(&rig.db,rig.ships[1].character,rig.system,map.constellation_id.unwrap(),map.region_id.unwrap()).await.unwrap();
        infinity_storage::dao::items::ship::position(&rig.db,rig.ships[1].ship,rig.system,[1.0e15,1000.0,0.0]).await.unwrap();
        let home=rig.sde.map.stations().find_map(|s|infinity_social::character::home_station::resolve(&rig.sde,s.station_id).ok()).unwrap();
        for ship in &rig.ships {
            crate::dao::characters::ship::tests::home_station(&rig.db,ship.character,home.station_id).await.unwrap();
        }
        let implant_type=rig.sde.types.iter().find(|t|t.category_id==Some(CATEGORY_IMPLANT)
            && t.group_id!=Some(GROUP_BOOSTER) && t.published==Some(true)
            && t.attribute(ATTR_NON_DESTRUCTIBLE).unwrap_or(0.0)==0.0).unwrap().type_id;
        let kept_implant=active_implant(&rig,rig.ships[0].character,implant_type).await;
        let lost_implant=active_implant(&rig,rig.ships[1].character,implant_type).await;
        let cargo_type=rig.sde.types.iter().find(|t|t.group_id==Some(GROUP_ICE_PRODUCT) && t.published==Some(true)).unwrap().type_id;
        let cargo_quantity=37_i64;
        transfers::insert(&rig.db,cargo_type,rig.ships[0].character,rig.ships[0].ship,FLAG_CARGO,cargo_quantity).await.unwrap();
        fixture::start_killmark_host(&root,&rig.db,&rig.sde,&rig.world).await;
        let mut hull_peer=rig.login(0).await;
        let mut pod_peer=rig.login(1).await;
        let hull=rig.ships[0].ship;
        let capsule=rig.ships[1].ship;
        let hull_owner=rig.ships[0].character;
        let pod_owner=rig.ships[1].character;
        assert!(rig.world.with(rig.system,move |s|s.fleet_broadcast_visible(hull_owner,capsule)
            && s.fleet_broadcast_visible(pod_owner,hull)).await.unwrap());
        let mut plan=Plan::new();
        let deadline=bounds(&rig).await;
        let hull_type=start_plan(&mut plan,"hull-start",&hull_peer,hull,100,&deadline,&rig).await;
        let pod_type=start_plan(&mut plan,"capsule-start",&pod_peer,capsule,100,&deadline,&rig).await;
        for (peer,ship,type_id) in [(&hull_peer,hull,hull_type),(&pod_peer,capsule,pod_type)] {
            plan.slim(peer.account,102,ship,Json::Null);
            plan.notice(peer.account,103,"OnRemoteMessage",json!([IMMEDIATE,{"shipTypeID":type_id}]));
        }
        for (observer,ship,character,type_id) in [(&hull_peer,capsule,pod_owner,pod_type),(&pod_peer,hull,hull_owner,hull_type)] {
            plan.slim(observer.account,200,ship,deadline.clone());
            plan.notice(observer.account,201,"OnRemoteMessage",json!([INITIATED_OTHER,{
                "charID":character,"shipTypeID":type_id,
                "timeRemaining":infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN)}]));
            plan.slim(observer.account,202,ship,Json::Null);
            plan.notice(observer.account,203,"OnRemoteMessage",json!([IMMEDIATE_OTHER,{"charID":character,"shipTypeID":type_id}]));
        }
        plan.session("hull-session",hull_peer.account,hull_peer.sid,
            json!({"shipid":[hull,{"$integer":{"min":1,"not":hull}}]}));
        plan.session("medical-session",pod_peer.account,pod_peer.sid,home_change(&rig,capsule,home));
        plan.state("hull-loss",hull_peer.account,json!({"replaced_by_capsule":true,"old_ball_absent":true,
            "implant_preserved":true,"wreck":true,"cargo_conserved":true,"one_report":true}));
        plan.state("capsule-loss",pod_peer.account,json!({"new_capsule_at_home":true,"old_capsule_deleted":true,
            "old_ball_absent":true,"implant_destroyed":true,"corpse":true,"one_report":true}));
        let mut capture=Capture::freeze(POLICY,"hull_capsule_loss",
            "client::tests::self_destruct::hull_and_capsule_expiry_use_real_loss",plan);
        rpc(&mut hull_peer,&mut capture,"hull-start","SelfDestruct",vec![Value::Int(hull)]).await;
        rpc(&mut pod_peer,&mut capture,"capsule-start","SelfDestruct",vec![Value::Int(capsule)]).await;
        for peer in [&mut hull_peer,&mut pod_peer] {
            until(peer,&mut capture,"notice-100","notification").await;
            until(peer,&mut capture,"notice-101","notification").await;
            until(peer,&mut capture,"notice-200","notification").await;
            until(peer,&mut capture,"notice-201","notification").await;
        }
        advance(&rig,COUNTDOWN+2).await;
        // Both real worker transactions and the connected Client loss finisher
        // must finish before durable assertions; receipt admission alone is not success.
        until(&mut hull_peer,&mut capture,"hull-session","session").await;
        until(&mut pod_peer,&mut capture,"medical-session","session").await;
        for peer in [&mut hull_peer,&mut pod_peer] {
            until(peer,&mut capture,"notice-102","notification").await;
            until(peer,&mut capture,"notice-103","notification").await;
            until(peer,&mut capture,"notice-202","notification").await;
            until(peer,&mut capture,"notice-203","notification").await;
        }
        let replacement=selection::ship_id(&rig.db,hull_owner).await.unwrap().unwrap();
        let hull_location=locations::current(&rig.db,hull_owner).await.unwrap().unwrap();
        assert_ne!(replacement,hull);
        assert_eq!(hull_location.station,None);
        assert_eq!(rig.world.online_session(hull_owner).unwrap().ship_id,Some(replacement));
        assert!(rig.world.ball(rig.system,replacement).await.is_some());
        let wreck=persistent_debris::by_source(&rig.db,hull).await.unwrap().unwrap();
        let reports=killmails::recent_character_losses(&rig.db,hull_owner,None,10).await.unwrap();
        assert_eq!(reports.len(),1);
        let dropped=fixture::loss_report_quantities(&reports[0].blob,false).get(&cargo_type).copied().unwrap_or(0);
        let total=fixture::loss_report_quantities(&reports[0].blob,true).get(&cargo_type).copied().unwrap_or(0);
        let physical=loading::load_items(&rig.db,loading::ItemQuery::Location(wreck.root)).await.unwrap()
            .iter().filter(|item|item.type_id==cargo_type).map(|item|item.quantity).sum::<i64>();
        assert_eq!(physical,dropped);
        assert_eq!(total,cargo_quantity);
        capture.state("hull-loss",hull_peer.account,json!({
            "replaced_by_capsule":inventory::type_id(&rig.db,replacement).await.unwrap()==Some(TYPE_CAPSULE),
            "old_ball_absent":rig.world.ball(rig.system,hull).await.is_none(),
            "implant_preserved":brain::get(&rig.db,hull_owner,kept_implant).await.unwrap().is_some(),
            "wreck":wreck.kind==persistent_debris::DebrisKind::Wreck,
            "cargo_conserved":total==cargo_quantity && physical==dropped,"one_report":reports.len()==1}));
        let reborn=selection::ship_id(&rig.db,pod_owner).await.unwrap().unwrap();
        let medical=locations::current(&rig.db,pod_owner).await.unwrap().unwrap();
        assert_ne!(reborn,capsule);
        assert_eq!((medical.station,medical.ship),(Some(home.station_id),Some(reborn)));
        let row=loading::load_items(&rig.db,loading::ItemQuery::Id(reborn)).await.unwrap().remove(0);
        assert_eq!((row.type_id,row.location_id),(TYPE_CAPSULE,home.station_id));
        let corpse=persistent_debris::by_source(&rig.db,capsule).await.unwrap().unwrap();
        let pod_reports=killmails::recent_character_losses(&rig.db,pod_owner,None,10).await.unwrap();
        capture.state("capsule-loss",pod_peer.account,json!({
            "new_capsule_at_home":row.type_id==TYPE_CAPSULE && row.location_id==home.station_id,
            "old_capsule_deleted":inventory::type_id(&rig.db,capsule).await.unwrap().is_none(),
            "old_ball_absent":rig.world.ball(rig.system,capsule).await.is_none(),
            "implant_destroyed":brain::get(&rig.db,pod_owner,lost_implant).await.unwrap().is_none(),
            "corpse":corpse.kind==persistent_debris::DebrisKind::Corpse,"one_report":pod_reports.len()==1}));
        advance(&rig,COUNTDOWN+2).await;
        assert_eq!(selection::ship_id(&rig.db,hull_owner).await.unwrap(),Some(replacement));
        assert_eq!(selection::ship_id(&rig.db,pod_owner).await.unwrap(),Some(reborn));
        assert_eq!(killmails::recent_character_losses(&rig.db,hull_owner,None,10).await.unwrap().len(),1);
        assert_eq!(killmails::recent_character_losses(&rig.db,pod_owner,None,10).await.unwrap().len(),1);
        capture.finish();
        hull_peer.close().await;
        pod_peer.close().await;
    })).await;
    rig.retire_sessions().await;
    for ship in &rig.ships {
        if let Some(meta)=persistent_debris::by_source(&rig.db,ship.ship).await.unwrap() {
            rig.world.remove_ball(rig.system,meta.root).await;
        }
        crate::services::ship::loss::tests::cleanup(&rig.db,
            fixture::Fixture { account:ship.account,character:ship.character },&[ship.ship]).await;
    }
    rig.world.flush_positions().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
    resume(result);
}
