//! Real public requests and ship RPCs over the shared dedicated-world fixture.
use super::{Fixture,resources,service,native,skyhook_fixture,capture,initial,calendar,combat,session};
#[path="events.rs"]
pub(super) mod events;
#[path="workforce.rs"]
mod workforce;
#[path="patrol.rs"]
mod patrol;
#[path="eligibility.rs"]
mod eligibility;
#[path="quick.rs"]
mod quick;
pub(super) async fn quick_phase(f:&Fixture) {quick::run(f).await;}
use crate::gateway::{self,message,mercenary_dens as api};
use infinity_storage::dao::{mercenary_dens as dao,items::{self,loading::ItemQuery}};
use infinity_core::{consts::{FLAG_CARGO,GROUP_SOLAR_SYSTEM},time::filetime_now};
use marshal::Value;
use prost_reflect::{DynamicMessage,Value as PV};
use serde_json::json;
use std::sync::Arc;

fn request(name:&str,item:Option<i64>)->DynamicMessage {
    let mut request=message::named(name).unwrap();
    if let Some(item)=item {message::sequential(&mut request,if name==api::GET {"id"}else{"mercenary_den"},item.try_into().unwrap()).unwrap();}
    request
}
async fn row(f:&Fixture,item:i64)->dao::Row {dao::get(&f.resources.db,item).await.unwrap().unwrap()}
async fn projection(f:&Fixture,item:i64)->service::model::Projection {
    let row=row(f,item).await;
    let policy=crate::lua::retained_mercenary_dens(&row.content_version).unwrap();
    let mut p=service::queries::project(&f.resources.db,row,policy).await.unwrap();
    p.cargo_extraction_enabled=service::components::extraction_enabled(&resources(f),&p.row).await.unwrap();p
}
async fn owner(f:&Fixture,gateway:&gateway::Gateway,capture:&mut capture::Capture,item:i64,label:&str) {
    let req=request(api::GET,Some(item));
    let response=gateway::mercenary_dens::tests::send(gateway,&req,f.ids.account,f.ids.characters[0]).await;
    let p=projection(f,item).await;
    capture.record_response(&req,&response,label,200,capture::owner(&p));
}
async fn quantity(f:&Fixture,item:i64)->i64 {
    items::loading::load_items(&f.resources.db,ItemQuery::Id(item)).await.unwrap().into_iter().map(|r|r.quantity).sum()
}
async fn drop(c:&mut crate::client::Client,system:i64,source:i64,quantity:i64)->Value {
    let args=[Value::list([Value::tuple([Value::Int(source),Value::Int(quantity)])]),Value::None,Value::Bool(false)];
    let bound=Value::tuple([Value::Int(system),Value::Int(GROUP_SOLAR_SYSTEM)]);
    native::call(c,"ship","Drop",&args,true,Some(&bound),&Value::None).await.unwrap()
}
fn launched(value:&Value,source:i64)->Option<i64> {
    let Value::Dict(entries)=value else {panic!("Drop dictionary")};
    let [(key,Value::List(result))]=entries.as_slice() else {panic!("one actual source")};
    assert_eq!(key.as_int(),Some(source));
    match result.as_slice() {[Value::Int(item)]=>Some(*item),[Value::Tuple(error)]=>{assert_eq!(error.len(),2);None},_=>panic!("actual batched launch result {result:?}")}
}
async fn gm(f:&Fixture,gateway:&gateway::Gateway,capture:&mut capture::Capture,item:i64,name:&str,level:u32,label:&str,ordinary:i64) {
    let mut req=request(name,Some(item));
    message::set(&mut req,if name==api::ANARCHY {"anarchy_level"}else{"development_level"},PV::U32(level)).unwrap();
    let before=row(f,item).await;
    capture.response(gateway,req.clone(),ordinary,f.ids.characters[1],&format!("{label}/ordinary"),403,json!({"status":403})).await;
    assert_eq!(row(f,item).await,before,"403 cannot settle or mutate den assets");
    let response=gateway::mercenary_dens::tests::send(gateway,&req,f.ids.account,f.ids.characters[0]).await;
    let committed=projection(f,item).await;
    assert_eq!(if name==api::ANARCHY {committed.row.anarchy}else{committed.row.development},i64::from(level));
    capture.record_response(&req,&response,label,200,json!({"simulation":capture::simulation(&committed)}));
}
pub(super) async fn extraction(f:&Fixture,c:&mut crate::client::Client,capture:&mut capture::Capture,item:i64,quantity:i64,success:bool,label:&str) {
    let before=row(f,item).await;let kind=service::production::current().unwrap().infomorph_type;
    let ship=c.session.int("shipid").unwrap();
    let cargo=||async {items::loading::load_items(&f.resources.db,ItemQuery::Location(ship)).await.unwrap().iter()
        .filter(|r|r.type_id==kind&&r.flag_id==FLAG_CARGO).map(|r|r.quantity).sum::<i64>()};
    let old=cargo().await;
    let args=[Value::Int(item),Value::str("mercenaryDen"),Value::str("ExtractInfomorphsToShip"),Value::Int(i64::from(FLAG_CARGO)),Value::Int(quantity)];
    let result=native::call(c,"beyonce","CallComponentFromClient",&args,true,Some(&Value::Int(before.system_id)),&Value::None).await;
    let after=row(f,item).await;
    if success {
        let returned=result.unwrap();assert_eq!(returned,Value::Int(quantity));
        assert_eq!(before.infomorphs-after.infomorphs,quantity);assert_eq!(cargo().await-old,quantity);
        capture.rpc(label,&returned,json!({"quantity":quantity}));
    }else{
        let infinity_service::call::CallError::User {msg,dict}=result.unwrap_err() else {panic!("business extraction refusal")};
        assert_eq!(after.infomorphs,before.infomorphs);assert_eq!(cargo().await,old);
        // The production UserError constructor is exactly the RPC's serialized exception.
        let error=infinity_service::values::user_error(&msg,dict);
        capture.rpc(label,&error,json!({"exception":"UserError","msg":msg}));
    }
}
async fn ordinary(f:&Fixture)->i64 {
    let ordinary=infinity_storage::dao::accounts::authentication::register(&f.resources.db,
        &format!("den-ordinary-{}",f.ids.characters[1]),b"fixture",0,0).await.unwrap().user_id;
    assert!(super::ORDINARY_ACCOUNT.set(ordinary).is_ok());
    eprintln!("den additional ordinary account receipt {}",ordinary);
    f.resources.db.execute("UPDATE game.characters SET user_id=$2 WHERE character_id=$1",
        &[&f.ids.characters[1],&ordinary]).await.unwrap();
    let grade=infinity_storage::dao::accounts::subscriptions::by_user(&f.resources.db,ordinary).await.unwrap();
    assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&f.resources.db,ordinary,
        infinity_service::subscriptions::ALPHA,None,None,grade.revision).await.unwrap());
    ordinary
}

pub(super) async fn run(f:&Fixture) {
    let policy=service::production::current().unwrap();calendar::check(&policy);
    assert_eq!(policy.activation_seconds,600);
    let ordinary=ordinary(f).await;
    let (mut c,_peer,mut pilot_events)=session::connect(f,0).await;
    let (mut ordinary_client,_ordinary_peer,_ordinary_events)=session::connect(f,1).await;
    let (mut hostile_client,_hostile_peer,_hostile_events)=session::connect(f,2).await;
    assert_eq!(ordinary_client.login.user_id,ordinary);assert_eq!(ordinary_client.login.role,0);
    let mut capture=capture::Capture::new();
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
    assert_eq!(maximum,(policy.absolute_maximum,policy.absolute_maximum));
    capture.response(&gateway,request(api::MAXIMUM,None),f.ids.account,f.ids.characters[0],"maximum-skilled-omega",200,json!([maximum.0,maximum.1])).await;
    capture.response(&gateway,request(api::MAXIMUM,None),ordinary,f.ids.characters[1],"maximum-alpha",200,json!([0,policy.absolute_maximum])).await;
    let hooks=initial::hooks(f).await;
    let (loadout,repair)=combat::warship(f,&mut c).await;
    let mut systems:Vec<_>=hooks.iter().map(|r|r.system_id).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let site=initial::site(f,&systems).await;systems.push(site.parent.system_id);
    // Canonical complete claim/epoch/capture/history/policy initialization,
    // before either paid Drop. Claims precede the saved online parents.
    let hubs=super::super::workforce_flow::scene::claimed_at(f,&systems,
        site.saved_at-infinity_core::consts::FILETIME_DAY*2).await;
    crate::services::skyhooks::recovery::restore(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    assert!(f.resources.world.with(site.parent.system_id,|_|()).await.is_none(),"the cold site is not loaded during the 600-second paid scene");
    let mut dens=Vec::new();let mut snapshots=Vec::new();let mut scenes=Vec::new();
    let mut stream=gateway::tests::notice_stream(&f.resources.world,[9;16],f.ids.characters[0],4096);
    for (index,hook) in hooks.iter().enumerate() {
        let radius=f64::from(f.resources.sde.types.get(policy.den_types[index]).unwrap().radius.unwrap())
            +f64::from(f.resources.sde.types.get(infinity_sde::space_components::skyhooks::TYPE_SKYHOOK).unwrap().radius.unwrap());
        let pos=[hook.x+radius+3000.0,hook.y,hook.z];session::place(f,&mut c,hook.system_id,pos).await;
        let ship=c.session.int("shipid").unwrap();
        let source=items::transfers::insert(&f.resources.db,policy.den_types[index],f.ids.characters[0],ship,FLAG_CARGO,2).await.unwrap();
        let (tx,rx)=tokio::sync::mpsc::unbounded_channel();
        f.resources.world.observe(hook.system_id,source,ship,tx).await.unwrap();
        if index==0 {
            let grade=infinity_storage::dao::accounts::subscriptions::by_user(&f.resources.db,f.ids.account).await.unwrap();
            assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&f.resources.db,f.ids.account,
                infinity_service::subscriptions::ALPHA,None,None,grade.revision).await.unwrap());
            assert_eq!(launched(&drop(&mut c,hook.system_id,source,1).await,source),None);
            assert_eq!(quantity(f,source).await,2,"subscription refusal preserves the complete personal source stack");
            let grade=infinity_storage::dao::accounts::subscriptions::by_user(&f.resources.db,f.ids.account).await.unwrap();
            assert!(infinity_storage::dao::accounts::subscriptions::set_grade(&f.resources.db,f.ids.account,
                infinity_service::subscriptions::OMEGA,None,None,grade.revision).await.unwrap());
        }
        let value=drop(&mut c,hook.system_id,source,1).await;let item=launched(&value,source).unwrap_or_else(||panic!("Omega personal Drop refused: type={} ship={ship} system={} source={source} actual={value:?}",policy.den_types[index],hook.system_id));
        assert_eq!(quantity(f,source).await,1);assert_eq!(quantity(f,item).await,1);
        let denied=drop(&mut c,hook.system_id,source,1).await;assert_eq!(launched(&denied,source),None);
        assert_eq!(quantity(f,source).await,1,"occupied skyhook preserves launch cargo");
        let committed=row(f,item).await;assert_eq!(committed.owner_id,f.ids.characters[0]);assert_eq!(committed.skyhook_id,hook.item_id);
        assert!(!committed.enabled);snapshots.push(events::Snapshot::at(&committed,filetime_now()));dens.push(committed);
        events::registration(&mut capture,&mut pilot_events,&format!("type-{index}"),&dens,Some(policy.den_types[index]),None);
        f.resources.world.with(hook.system_id,|_|()).await.unwrap();
        assert!(f.resources.world.after(hook.system_id,1100).await);
        let mut scene=events::Scene::new(hook.system_id,rx);
        scene.capture(f,&mut capture,&snapshots,&format!("type-{index}/deploy")).await;scenes.push((source,scene));
        extraction(f,&mut c,&mut capture,item,1,false,&format!("type-{index}/unactivated-extraction")).await;
    }
    for (index,(_,scene)) in scenes.iter_mut().enumerate() {
        scene.capture(f,&mut capture,&snapshots,&format!("type-{index}/pre-activation")).await;
    }
    let due=dens.iter().map(|r|r.activation_at).max().unwrap();skyhook_fixture::wait_until(due).await;
    for index in 0..dens.len() {
        let item=dens[index].item_id;service::deadlines::advance(&resources(f),item,filetime_now()).await.unwrap();
        dens[index]=row(f,item).await;assert!(dens[index].enabled);
        assert_eq!(dens[index].evolution_paused_at,None);
        snapshots[index]=events::Snapshot::at(&dens[index],filetime_now());
    }
    // One scene batch may contain both dens: freeze every completed activation
    // before comparing that batch with its preceding deployment snapshots.
    for index in 0..dens.len() {
        let item=dens[index].item_id;
        owner(f,&gateway,&mut capture,item,&format!("type-{index}/owner-running")).await;
        assert!(f.resources.world.after(dens[index].system_id,1100).await);
        scenes[index].1.capture(f,&mut capture,&snapshots,&format!("type-{index}/active")).await;
    }
    capture.response(&gateway,request(api::GET,Some(dens[0].item_id)),ordinary,f.ids.characters[1],"owner-nonowner",404,json!({"exception":"UnknownMercenaryDen"})).await;
    capture.response(&gateway,request(api::GET,Some(1)),f.ids.account,f.ids.characters[0],"owner-missing",404,json!({"exception":"UnknownMercenaryDen"})).await;
    let owned=service::queries::owned(&f.resources.db,f.ids.characters[0]).await.unwrap();
    assert_eq!(owned.len(),2);
    capture.response(&gateway,request(api::OWNED,None),f.ids.account,f.ids.characters[0],"owned-nonempty",200,json!(owned)).await;
    events::notices(f,&mut capture,&mut stream.rx,"activated").await;
    let hub=hubs.iter().find(|(_,s)|*s==hooks[0].system_id).unwrap().0;
    let budget=workforce::install(f,hub,&hooks[0],&mut c).await;
    gm(f,&gateway,&mut capture,dens[0].item_id,api::ANARCHY,100,"gm-anarchy",ordinary).await;
    workforce::assert_committed(f,hub,&hooks[0],budget).await;
    gm(f,&gateway,&mut capture,dens[0].item_id,api::DEVELOPMENT,100,"gm-development",ordinary).await;
    events::notices(f,&mut capture,&mut stream.rx,"gm-stages").await;
    patrol::run(f,&mut hostile_client,dens[1].item_id,dens[0].item_id).await;
    let historical=initial::historical(f,&site).await;
    service::recovery::recover_all(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    let generated=row(f,historical.producer).await;
    assert!(generated.enabled&&!generated.orphaned&&generated.production_paused_at.is_none());
    assert_eq!(generated.skyhook_id,historical.parent);
    assert!(generated.production_ordinal>=2&&generated.infomorphs>0,"normal persistent recovery generates the initially empty stock");
    let owned=service::queries::owned(&f.resources.db,f.ids.characters[0]).await.unwrap();
    assert_eq!(owned.len(),4);assert!(owned.contains(&historical.orphan)&&owned.contains(&historical.producer));
    assert!(f.resources.world.with(historical.system,|_|()).await.is_none(),"no historical actor before the real player's cold entry");
    combat::orphan_extract_and_die(f,&mut c,&mut capture,historical.orphan,&mut pilot_events,repair).await;
    owner(f,&gateway,&mut capture,historical.producer,"owner-production-settled").await;
    combat::produced_stock(f,&mut c,&mut capture,historical.producer).await;
    combat::paid_reinforcement(f,&mut c,dens[0].item_id,&loadout,&mut capture).await;
    owner(f,&gateway,&mut capture,dens[0].item_id,"owner-reinforced-paused").await;
    extraction(f,&mut c,&mut capture,dens[0].item_id,1,false,"reinforced-extraction-refused").await;
    dens[0]=row(f,dens[0].item_id).await;
    snapshots[0]=events::Snapshot::at(&dens[0],filetime_now());
    assert!(f.resources.world.after(dens[0].system_id,1100).await);
    for (index,(_,scene)) in scenes.iter_mut().enumerate() {
        scene.capture(f,&mut capture,&snapshots,&format!("type-{index}/reinforced")).await;
    }
    events::notices(f,&mut capture,&mut stream.rx,"reinforced").await;
    combat::publish_definitions(f,&mut capture,&mut stream.rx).await;
    for (observer,_) in scenes {f.resources.world.unobserve_wait(observer).await;}
    capture.save();
    c.leave_world().await.expect("owner's actual selected ship settles before restart");
    ordinary_client.leave_world().await.expect("ordinary live client leaves before restart");
    combat::restart_child(f).await;
}
