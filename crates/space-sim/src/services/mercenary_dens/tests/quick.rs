//! Immediate real producer coverage, independent of the 600-second activation clock.
//! Cold completed phases supply read state; fresh Drop still follows ordinary placement.
use super::*;
pub(super) async fn run(f:&Fixture) {
    let policy=service::production::current().unwrap();calendar::check(&policy);
    let ordinary=ordinary(f).await;
    let (mut c,_peer,mut pilot_events)=session::connect(f,0).await;
    let (mut ordinary_client,_ordinary_peer,_ordinary_events)=session::connect(f,1).await;
    let (mut hostile,_hostile_peer,_hostile_events)=session::connect(f,2).await;
    assert_eq!(ordinary_client.login.user_id,ordinary);assert_eq!(ordinary_client.login.role,0);
    let mut capture=capture::Capture::phase("quick/");
    let gateway=gateway::Gateway::new(f.resources.db.clone(),f.resources.world.clone(),Arc::new(infinity_config::Config::default()));
    capture.response(&gateway,request(api::OWNED,None),ordinary,f.ids.characters[1],"owned-empty",200,json!([])).await;
    let grade=infinity_storage::dao::accounts::subscriptions::by_user(&f.resources.db,f.ids.account).await.unwrap();
    assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&f.resources.db,f.ids.account,
        infinity_service::subscriptions::OMEGA,None,None,grade.revision).await.unwrap());
    eligibility::expert(f,&gateway,&mut capture,&mut c).await;
    let rank=infinity_social::skills::training::skill_type(&f.resources.sde,policy.skill_type).rank;
    infinity_storage::dao::skills::training::set_level(&f.resources.db,f.ids.characters[0],policy.skill_type,5,
        infinity_social::skills::formulas::sp_for_level(rank,5)).await.unwrap();
    let maximum=service::authority::maximum(&f.resources.db,&f.resources.sde,f.ids.characters[0],filetime_now()).await.unwrap();
    capture.response(&gateway,request(api::MAXIMUM,None),f.ids.account,f.ids.characters[0],"maximum-skilled-omega",200,json!([maximum.0,maximum.1])).await;
    let alpha=service::authority::maximum(&f.resources.db,&f.resources.sde,f.ids.characters[1],filetime_now()).await.unwrap();
    assert_eq!(alpha.0,0);
    capture.response(&gateway,request(api::MAXIMUM,None),ordinary,f.ids.characters[1],"maximum-alpha",200,json!([alpha.0,alpha.1])).await;
    assert!(maximum.0>=5,"three completed read snapshots and two fresh personal Drops stay within the actual limit");
    let mut sites=Vec::new();let mut systems=Vec::new();
    for _ in 0..5 {let site=initial::site(f,&systems).await;systems.push(site.parent.system_id);sites.push(site);}
    let hubs=super::super::super::workforce_flow::scene::claimed_at(f,&systems,
        sites[0].saved_at-infinity_core::consts::FILETIME_DAY*2).await;
    crate::services::skyhooks::recovery::restore(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    let mut rows=Vec::new();
    for (index,(type_id,paused)) in [(policy.den_types[0],false),(policy.den_types[1],false),(policy.den_types[0],true)].into_iter().enumerate() {
        assert!(f.resources.world.with(sites[index].parent.system_id,|_|()).await.is_none());
        let item=initial::query_phase(f,&sites[index],type_id,paused).await;rows.push(row(f,item).await);
    }
    service::recovery::recover_all(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    for index in 0..rows.len() {
        rows[index]=row(f,rows[index].item_id).await;let r=&rows[index];
        f.resources.world.system(r.system_id).await.unwrap();
        let ball=f.resources.world.ball(r.system_id,r.item_id).await.unwrap();
        let source=f.resources.world.ball(c.session.int("solarsystemid2").unwrap(),c.session.int("shipid").unwrap()).await.unwrap();
        session::place(f,&mut c,r.system_id,[ball.pos[0]+f64::from(ball.radius)+f64::from(source.radius)+50.0,ball.pos[1],ball.pos[2]]).await;
        owner(f,&gateway,&mut capture,r.item_id,if index==2 {"type-0/owner-paused"}else if index==0 {"type-0/owner-running"}else{"type-1/owner-running"}).await;
        let (tx,rx)=tokio::sync::mpsc::unbounded_channel();f.resources.world.observe(r.system_id,r.item_id,c.session.int("shipid").unwrap(),tx).await.unwrap();
        let mut scene=events::Scene::new(r.system_id,rx);
        scene.capture(f,&mut capture,&[events::Snapshot::at(r,filetime_now())],&format!("completed-{index}")).await;
        f.resources.world.unobserve_wait(r.item_id).await;
    }
    capture.response(&gateway,request(api::GET,Some(rows[0].item_id)),ordinary,f.ids.characters[1],"owner-nonowner",404,json!({"exception":"UnknownMercenaryDen"})).await;
    capture.response(&gateway,request(api::GET,Some(1)),f.ids.account,f.ids.characters[0],"owner-missing",404,json!({"exception":"UnknownMercenaryDen"})).await;
    let owned=service::queries::owned(&f.resources.db,f.ids.characters[0]).await.unwrap();assert_eq!(owned.len(),3);
    capture.response(&gateway,request(api::OWNED,None),f.ids.account,f.ids.characters[0],"owned-nonempty",200,json!(owned)).await;
    let mut stream=gateway::tests::notice_stream(&f.resources.world,[6;16],f.ids.characters[0],4096);
    let hub=hubs.iter().find(|(_,system)|*system==sites[0].parent.system_id).unwrap().0;
    let budget=workforce::install(f,hub,&sites[0].parent,&mut c).await;
    gm(f,&gateway,&mut capture,rows[0].item_id,api::ANARCHY,100,"gm-anarchy",ordinary).await;
    workforce::assert_committed(f,hub,&sites[0].parent,budget).await;
    gm(f,&gateway,&mut capture,rows[0].item_id,api::DEVELOPMENT,100,"gm-development",ordinary).await;
    events::notices(f,&mut capture,&mut stream.rx,"gm-stages").await;
    assert_eq!(rows[1].type_id,85980,"the actual Seneschal type drives its authored real response");
    patrol::run(f,&mut hostile,rows[1].item_id,rows[0].item_id).await;
    for index in 0..2 {
        let hook=&sites[3+index].parent;let type_id=policy.den_types[index];
        f.resources.world.system(hook.system_id).await.unwrap();
        let radius=f64::from(f.resources.sde.types.get(infinity_sde::space_components::skyhooks::TYPE_SKYHOOK).unwrap().radius.unwrap())
            +f64::from(f.resources.sde.types.get(type_id).unwrap().radius.unwrap());
        session::place(f,&mut c,hook.system_id,[hook.x+radius+3000.0,hook.y,hook.z]).await;
        let ship=c.session.int("shipid").unwrap();
        let source=items::transfers::insert(&f.resources.db,type_id,f.ids.characters[0],ship,FLAG_CARGO,2).await.unwrap();
        let (tx,rx)=tokio::sync::mpsc::unbounded_channel();f.resources.world.observe(hook.system_id,source,ship,tx).await.unwrap();
        let value=drop(&mut c,hook.system_id,source,1).await;
        let item=launched(&value,source).unwrap_or_else(||panic!("actual outside-spheres Drop refused: type={type_id} result={value:?}"));
        assert_eq!(quantity(f,source).await,1);assert_eq!(quantity(f,item).await,1);
        assert_eq!(launched(&drop(&mut c,hook.system_id,source,1).await,source),None);
        assert_eq!(quantity(f,source).await,1,"occupied-parent refusal preserves the real cargo stack");
        let committed=row(f,item).await;assert!(!committed.enabled);assert_eq!(committed.skyhook_id,hook.item_id);rows.push(committed.clone());
        events::registration(&mut capture,&mut pilot_events,&format!("type-{index}"),&rows,Some(type_id),None);
        let mut scene=events::Scene::new(hook.system_id,rx);
        scene.capture(f,&mut capture,&[events::Snapshot::at(&committed,filetime_now())],&format!("type-{index}/fresh-drop")).await;
        f.resources.world.unobserve_wait(source).await;
    }
    capture.save();
    c.leave_world().await.unwrap();ordinary_client.leave_world().await.unwrap();
}
