//! Natural NPC combat death, retained offline damage and real boundary full loss.
use super::{fixture::{Scene,Pilot},flow,assertions,capture::Capture};
use infinity_storage::dao::abyssal as dao;
use infinity_service::identity::Identity;
use marshal::Value;
use std::time::Duration;

pub(super) async fn run() {
    let scene=Scene::new().await;
    let mut pilots=Vec::new();
    let result=crate::tests::catch_scenario(Box::pin(async {
        let mut capture=Capture::new("loss_offline");
        pilots.push(scene.pilot(2,false).await);
        let pilot=pilots.last_mut().unwrap();
        let run=flow::deploy(&scene,&mut capture,pilot,"offline",vec![]).await;
        let system=pilot.client.session.int("solarsystemid").unwrap();
        let ship=pilot.owner.ship;
        let character=pilot.owner.character;
        let mut attacker=None;
        for object in dao::objects::list(&scene.db,run.run_id).await.unwrap().into_iter()
            .filter(|o|o.room==1 && o.kind==dao::types::ObjectKind::RequiredNpc) {
            let ty=scene.world.ball(system,object.object_id).await.expect("live Room 1 required NPC ball").type_id;
            let data=scene.sde.types.get(ty).unwrap();
            use infinity_core::consts::dogma::{ATTR_EM_DAMAGE,ATTR_ENTITY_MISSILE_TYPE,ATTR_EXPLOSIVE_DAMAGE,ATTR_KINETIC_DAMAGE,ATTR_THERMAL_DAMAGE};
            if [ATTR_ENTITY_MISSILE_TYPE,ATTR_EM_DAMAGE,ATTR_THERMAL_DAMAGE,ATTR_KINETIC_DAMAGE,ATTR_EXPLOSIVE_DAMAGE]
                .into_iter().any(|attr|data.attribute(attr).unwrap_or(0.0)>0.0) {
                attacker=Some(object.object_id);
                break;
            }
        }
        super::fixture::approach(&mut pilot.client,attacker.expect("real armed Room 1 required NPC")).await;
        let initial=scene.world.with(system,move |s|(s.combat_membership_generation(ship).unwrap(),s.combat_health_scalars(ship).unwrap())).await.unwrap();
        let identity=Identity::from_session(&pilot.client.session);
        let sid=pilot.client.session.sid;
        crate::services::presence::leave(&identity,Some(pilot.owner.account),&scene.db,&scene.world,&pilot.client.chat,&scene.sde,
            Some(system),Some(sid),||{}).await.unwrap();
        assert!(!scene.world.is_online(character));
        assert!(scene.world.ball(system,ship).await.is_some(),"disconnect leaves the actual hull attackable");
        let damaged=tokio::time::timeout(Duration::from_secs(180),async {
            loop {
                let state=scene.world.with(system,move |s|(s.combat_membership_generation(ship),s.combat_health_scalars(ship))).await.unwrap();
                assert_eq!(state.0,Some(initial.0),"offline ship cannot be replaced or resurrected");
                let health=state.1.expect("reconnect before the natural hull death");
                if health.1.iter().zip(initial.1.1).any(|(now,before)|*now<before) {break health;}
                assert!(scene.world.after(system,100).await);
            }
        }).await.expect("real NPC weapon cycles must hit the offline ship");
        assert!(damaged.1.iter().zip(initial.1.1).any(|(now,before)|*now<before));
        reconnect(&scene,pilot,system,initial.0).await;
        flow::ready(&mut capture,pilot,"damaged-offline-ship-reconnected",vec!["offline-vulnerable","reconnect-identity"]).await;
        assert_eq!(dao::runs::get(&scene.db,run.run_id).await.unwrap().unwrap().deadline,run.deadline);
        assertions::member(&pilot.client,run.run_id,1).await;
        wait_for_loss(&scene,pilot,system,Duration::from_secs(360)).await;
        assertions::full_loss(&scene.db,&scene.world,run.run_id,character,ship,pilot.implant,scene.home).await;
        // Use the actual medical identity for the post-loss Ready RPC, never the
        // destroyed hull cached by the former transport.
        refresh_medical(pilot).await;
        flow::ready(&mut capture,pilot,"natural-npc-full-loss-committed",vec!["combat-loss"]).await;

        pilots.push(scene.pilot(1,false).await);
        let pilot=pilots.last_mut().unwrap();
        let run=flow::deploy(&scene,&mut capture,pilot,"boundary",vec![]).await;
        let system=pilot.client.session.int("solarsystemid").unwrap();
        let ship=pilot.owner.ship;
        let radius=scene.content.definitions.boundary.lethal_radius;
        scene.world.with(system,move |s|s.command(ship,move |ball,_,_| {ball.pos=[radius+f64::from(ball.radius)+1.0,0.0,0.0];ball.vel=[0.0;3];Vec::new()})).await.unwrap();
        wait_for_loss(&scene,pilot,system,Duration::from_secs(120)).await;
        assertions::full_loss(&scene.db,&scene.world,run.run_id,pilot.owner.character,ship,pilot.implant,scene.home).await;
        refresh_medical(pilot).await;
        flow::ready(&mut capture,pilot,"real-boundary-hazard-full-loss",vec!["boundary-or-timeout"]).await;
        capture.finish();
    })).await;
    scene.cleanup(pilots).await;
    if let Err(panic)=result {std::panic::resume_unwind(panic);}
}

async fn reconnect(scene:&Scene,pilot:&mut Pilot,system:i64,generation:u64) {
    let character=pilot.owner.character;
    let ship=pilot.owner.ship;
    let selected=infinity_storage::dao::characters::selection::selected(&scene.db,character,pilot.owner.account).await.unwrap().unwrap();
    let before=scene.world.with(system,move |s|(s.combat_membership_generation(ship),s.combat_health_scalars(ship))).await.unwrap();
    let prepared=crate::services::presence::prepare(&scene.db,&scene.world,&scene.sde,character,&selected,|_|Ok(())).await.unwrap();
    assert_eq!(prepared.ship_id,ship);
    assert_eq!(prepared.cloak_until,None,"Abyss reconnect receives no recovery cloak");
    let (mut client,peer)=crate::services::tests::client_with_sde(scene.db.clone(),character,scene.sde.clone()).await;
    client.world=scene.world.clone();
    client.login.user_id=pilot.owner.account;
    let attributes=pilot.client.session.attributes().map(|(k,v)|(k,v.clone())).collect::<Vec<_>>();
    client.session.apply(attributes);
    let identity=Identity::from_session(&client.session);
    let online=infinity_core::session::OnlineSession::from_session(&client.session).expect("reconnecting selected session");
    crate::services::presence::online(&identity,&scene.world,&client.chat,client.notify_tx.clone(),None,online);
    let after=scene.world.with(system,move |s|(s.combat_membership_generation(ship),s.combat_health_scalars(ship),s.ball(ship).unwrap().cloak)).await.unwrap();
    assert_eq!(before.0,Some(generation));
    assert_eq!(after.0,Some(generation),"same live combat incarnation");
    assert_eq!(after.2,0);
    let before_health=before.1.unwrap();
    let after_health=after.1.unwrap();
    assert_eq!(after_health.0,before_health.0,"same evaluated maximum HP");
    assert!(after_health.1[1..].iter().zip(&before_health.1[1..]).all(|(a,b)|a<=b),"reconnect never repairs armor or hull");
    if before_health.1[0]<before_health.0[0] {
        assert!(after_health.1[0]<after_health.0[0],"reconnect does not cold-load full shields; normal shield regeneration remains enabled");
    }
    pilot.client=client;
    pilot._peer=peer;
}

async fn wait_for_loss(scene:&Scene,pilot:&Pilot,system:i64,budget:Duration) {
    let run=pilot.run.unwrap();
    tokio::time::timeout(budget,async {
        loop {
            let member=dao::members::get(&scene.db,run,pilot.owner.character).await.unwrap().unwrap();
            // Member loss commits before post-loss actor cleanup releases the leases.
            if member.state==dao::types::MemberState::Lost && dao::leases::list(&scene.db,run).await.unwrap().is_empty() {break}
            assert!(scene.world.after(system,100).await);
        }
    }).await.expect("actual combat or destiny-boundary loss must settle within the bounded scenario");
}

async fn refresh_medical(pilot:&mut Pilot) {
    let location=infinity_storage::dao::characters::ship::current(&pilot.client.db,pilot.owner.character).await.unwrap().unwrap();
    pilot.client.session.apply(vec![("shipid",Value::Int(location.ship.unwrap())),("stationid",Value::Int(location.station.unwrap())),
        ("solarsystemid",Value::None),("solarsystemid2",Value::Int(location.system.unwrap()))]);
}
