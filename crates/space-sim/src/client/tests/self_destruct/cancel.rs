//! Cancellation and real disconnect/relogin keep the original hull alive.
//! Both checks advance beyond the original 120-second actor deadline.
use super::*;

pub(super) async fn scenario() {
    let rig=Box::pin(Rig::new()).await;
    let result=crate::tests::catch_scenario(Box::pin(async {
        let mut peer=rig.login(0).await;
        let mut witness=rig.login(1).await;
        let ship=rig.ships[0].ship;
        let character=rig.ships[0].character;
        let witness_character=witness.character;
        assert!(rig.world.with(rig.system,move |s|s.fleet_broadcast_visible(witness_character,ship)).await.unwrap());
        let generation=rig.world.with(rig.system,move |s|s.combat_membership_generation(ship)).await.unwrap().unwrap();
        let mut plan=Plan::new();
        let deadline=bounds(&rig).await;
        let type_id=start_plan(&mut plan,"start",&peer,ship,1,&deadline,&rig).await;
        abort_plan(&mut plan,"abort",&peer,ship,3);
        plan.slim(witness.account,200,ship,deadline.clone());
        plan.notice(witness.account,201,"OnRemoteMessage",json!([INITIATED_OTHER,{
            "charID":character,"shipTypeID":type_id,
            "timeRemaining":infinity_core::time::filetime_ticks_from_seconds(COUNTDOWN)}]));
        plan.slim(witness.account,202,ship,Json::Null);
        plan.notice(witness.account,203,"OnRemoteMessage",json!([ABORTED_OTHER,{
            "charID":character,"timeLeft":abort_interval()}]));
        plan.state("cancelled-past-deadline",peer.account,json!({"hull_alive":true,"no_countdown":true,"no_loss":true}));
        start_plan(&mut plan,"depart",&peer,ship,5,&deadline,&rig).await;
        plan.state("replacement-past-deadline",peer.account,json!({"hull_alive":true,"membership_changed":true,"session_changed":true,"no_loss":true}));
        let mut capture=Capture::freeze(POLICY,"start_cancel",
            "client::tests::self_destruct::abort_and_departure_keep_hulls_alive_past_deadline",plan);
        tokio::time::timeout(ABORT_ACTION_WINDOW,Box::pin(async {
            rpc(&mut peer,&mut capture,"start","SelfDestruct",vec![Value::Int(ship)]).await;
            until(&mut peer,&mut capture,"notice-1","notification").await;
            until(&mut peer,&mut capture,"notice-2","notification").await;
            until(&mut witness,&mut capture,"notice-200","notification").await;
            until(&mut witness,&mut capture,"notice-201","notification").await;
            advance(&rig,ABORT_ADVANCE_SECONDS).await;
            rpc(&mut peer,&mut capture,"abort","AbortSelfDestruct",vec![Value::Int(ship)]).await;
            until(&mut peer,&mut capture,"notice-3","notification").await;
            until(&mut peer,&mut capture,"notice-4","notification").await;
            until(&mut witness,&mut capture,"notice-202","notification").await;
            until(&mut witness,&mut capture,"notice-203","notification").await;
        })).await.expect("start/17 simulated seconds/abort exceeded independent wall-clock budget");
        witness.close().await;
        advance(&rig,COUNTDOWN+2).await;
        let ball=rig.world.ball(rig.system,ship).await.unwrap();
        capture.state("cancelled-past-deadline",peer.account,json!({
            "hull_alive":current_ship_exists(&rig,0,ship).await,
            "no_countdown":!ball.slim.iter().any(|(key,_)|*key=="selfDestructTime"),
            "no_loss":!killmails::victim_exists(&rig.db,ship).await.unwrap()}));
        rpc(&mut peer,&mut capture,"depart","SelfDestruct",vec![Value::Int(ship)]).await;
        until(&mut peer,&mut capture,"notice-5","notification").await;
        until(&mut peer,&mut capture,"notice-6","notification").await;
        let old_session=peer.sid;
        peer.close().await;
        let replacement=rig.login(0).await;
        advance(&rig,COUNTDOWN+2).await;
        let new_generation=rig.world.with(rig.system,move |s|s.combat_membership_generation(ship)).await.unwrap().unwrap();
        capture.state("replacement-past-deadline",replacement.account,json!({
            "hull_alive":current_ship_exists(&rig,0,ship).await,
            "membership_changed":new_generation!=generation,
            "session_changed":rig.world.online_session(character).unwrap().session_id!=old_session,
            "no_loss":!killmails::victim_exists(&rig.db,ship).await.unwrap()}));
        capture.finish();
        replacement.close().await;
    })).await;
    rig.cleanup().await;
    resume(result);
}
