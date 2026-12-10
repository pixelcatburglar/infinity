//! Shared real orbital scene using the existing Hub integration fixture.
//! Deployment flows use real deadlines; the combat restore fixture starts offline.
use super::fixture::Fixture;
use crate::services::skyhooks::{self as service,model::Resources};
use infinity_storage::dao::{skyhooks,items};
pub(super) async fn wait_until(due:i64) {
    let remaining=(due-infinity_core::time::filetime_now()).max(0);
    let millis=infinity_core::time::ms_from_filetime_ticks(remaining);
    tokio::time::sleep(std::time::Duration::from_millis(u64::try_from(millis).unwrap()+1)).await;
}
pub(super) async fn deploy(f:&Fixture,pilot:usize)->(Resources,i64) {
    deploy_kind(f,pilot,true).await
}
pub(super) async fn deploy_capacity(f:&Fixture,pilot:usize)->(Resources,i64) {
    deploy_kind(f,pilot,false).await
}
async fn deploy_kind(f:&Fixture,pilot:usize,reagents:bool)->(Resources,i64) {
    let resources=Resources {db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()};
    let definitions=service::production::current().unwrap();
    let occupied=skyhooks::list(&resources.db,Some(f.ids.systems[0]),None).await.unwrap();
    let planet=definitions.resources.planets.iter().filter(|planet|!occupied.iter().any(|row|row.planet_id==planet.planet))
        .find(|planet|(if reagents {!planet.reagents.is_empty()} else {planet.power>0 || planet.workforce>0})
            && resources.sde.map.celestial(planet.planet).is_some_and(|body|body.solar_system_id==Some(f.ids.systems[0])))
        .expect("fixture system has the requested unoccupied resource planet");
    let body=resources.sde.map.celestial(planet.planet).unwrap();
    let radius=f64::from(resources.sde.celestial_radius(body));
    let policy=crate::lua::content_policy(crate::lua::content::skyhooks::NAMESPACE).unwrap();
    let rules=policy.skyhooks().unwrap();
    let position=[body.x.unwrap()+radius+rules.orbit_min_clearance_m.max(radius*rules.orbit_radius_fraction),body.y.unwrap(),body.z.unwrap()];
    f.install_pilot(pilot,0,position).await;
    let source=items::transfers::insert(&resources.db,infinity_sde::space_components::skyhooks::TYPE_SKYHOOK,f.ids.characters[pilot],f.ids.ships[pilot],infinity_core::consts::FLAG_CARGO,1).await.unwrap();
    assert!(service::deployment::deploy(resources.clone(),f.identity(pilot),source,1,Some(f.ids.characters[pilot])).await.is_err());
    let item=service::deployment::deploy(resources.clone(),f.identity(pilot),source,1,Some(f.ids.corps[pilot])).await.unwrap();
    let initial=skyhooks::read(&resources.db,item).await.unwrap().unwrap();
    assert_eq!(initial.item_id,source);assert_eq!(initial.silo_id.is_some(),!planet.reagents.is_empty());assert!(!initial.active);
    (resources,item)
}
pub(super) async fn activate(resources:&Resources,item:i64)->skyhooks::SkyhookRow {
    let row=skyhooks::read(&resources.db,item).await.unwrap().unwrap();
    wait_until(row.activation_at.unwrap()).await;
    service::deadlines::advance(resources,item,infinity_core::time::filetime_now()).await.unwrap();
    let row=skyhooks::read(&resources.db,item).await.unwrap().unwrap();
    assert!(row.active);assert_eq!(row.activation_at,None);
    row
}
pub(super) async fn modify(f:&Fixture,resources:&Resources,item:i64,secure:u32,surplus:u32) {
    use prost_reflect::{ReflectMessage,Value};
    use crate::gateway::{self,message};
    let row=skyhooks::read(&resources.db,item).await.unwrap().unwrap();
    let definitions=service::production::current().unwrap();
    let planet=definitions.resources.planets.iter().find(|planet|planet.planet==row.planet_id).unwrap();
    let mut request=message::named(gateway::skyhooks::MODIFY).unwrap();
    message::sequential(&mut request,"skyhook",u64::try_from(item).unwrap()).unwrap();
    let mut changes=Vec::new();
    for reagent in &planet.reagents {
        let mut change=message::child(&request.descriptor(),"reagents").unwrap();
        message::sequential(&mut change,"reagent",u64::try_from(reagent.type_id).unwrap()).unwrap();
        message::set(&mut change,"secured_stock",Value::U32(secure)).unwrap();
        message::set(&mut change,"unsecured_stock",Value::U32(surplus)).unwrap();
        message::set(&mut change,"now",Value::Bool(true)).unwrap();
        changes.push(Value::Message(change));
    }
    message::set(&mut request,"reagents",Value::List(changes)).unwrap();
    let gateway=gateway::Gateway::new(resources.db.clone(),resources.world.clone(),std::sync::Arc::new(infinity_config::Config::default()));
    let response=gateway::sov_resources::tests::send(&gateway,&request,f.ids.account,f.ids.characters[0]).await;
    assert_eq!(response.status_code,200,"real ModifyReagents: {}",response.status_message);
}
pub(super) fn online(f:&Fixture,pilot:usize)->tokio::sync::mpsc::UnboundedReceiver<(String,Vec<marshal::Value>)> {
    let (tx,rx)=tokio::sync::mpsc::unbounded_channel();
    let identity=f.identity(pilot);
    f.resources.world.register_pilot(identity.char_id,tx);
    f.resources.world.set_online_session(identity.char_id,Some(infinity_core::session::OnlineSession { corp_account_key: None,
        character_id:identity.char_id,user_id:Some(f.ids.account),session_id:identity.char_id,
        ship_id:identity.ship_id,station_id:None,system_id:identity.system_id,corporation_id:Some(identity.corp_id),
        alliance_id:Some(f.ids.alliances[usize::from(pilot==2)]),faction_id:None,fleet_id:None,
        role:infinity_core::consts::GM_ROLES,corporation_role:infinity_core::consts::ROLE_DIRECTOR,
    }));
    rx
}

/// Initial durable world after a completed siege, before any skyhook actor load.
/// Condition attributes and the lifecycle row describe the same one-HP hull.
pub(super) async fn hull_vulnerable(f:&Fixture)->(Resources,i64) {
    hull_fixture(f,InitialHull::Vulnerable,true,f.ids.systems[0],None).await
}
/// A complete offline siege snapshot whose normal inactivity repair is due.
pub(super) async fn repair_due(f:&Fixture)->(Resources,i64) {
    hull_fixture(f,InitialHull::RepairDue,true,f.ids.systems[0],None).await
}
pub(super) async fn runtime_ready(f:&Fixture)->(Resources,i64) {
    hull_fixture(f,InitialHull::RuntimeReady,true,f.ids.systems[0],None).await
}
/// A complete already-active capacity orbital, without a reagent silo.
pub(super) async fn capacity_ready(f:&Fixture,system:i64)->(Resources,i64) {
    hull_fixture(f,InitialHull::RuntimeReady,false,system,None).await
}
/// Initial capacity already present before this historical claim, with the
/// same activation/siege prehistory as ordinary restored orbitals.
pub(super) async fn historical_capacity_ready(f:&Fixture,system:i64,claimed_at:i64)->(Resources,i64) {
    hull_fixture(f,InitialHull::RuntimeReady,false,system,Some(claimed_at)).await
}
#[derive(Clone,Copy)]
enum InitialHull { Vulnerable,RepairDue,RuntimeReady }
async fn hull_fixture(f:&Fixture,initial:InitialHull,reagents:bool,system:i64,history_base:Option<i64>)->(Resources,i64) {
    use infinity_core::consts::{FILETIME_SECOND,dogma::{ATTR_ARMOR_HP,ATTR_STRUCTURE_HP,ATTR_SHIELD_CAPACITY,ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE}};
    use infinity_sde::space_components::skyhooks::{TYPE_SKYHOOK,TYPE_REAGENT_SILO};
    use infinity_service::call::db_err;
    let resources=Resources {db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()};
    let definitions=service::production::current().unwrap();
    let policy=crate::lua::content_policy(crate::lua::content::skyhooks::NAMESPACE).unwrap();
    let rules=policy.skyhooks().unwrap().clone();
    let runtime_ready=matches!(initial,InitialHull::RuntimeReady);
    let owner=if runtime_ready {0}else{2};
    let corporation=f.ids.corps[owner];
    let alliance=Some(f.ids.alliances[usize::from(owner==2)]);
    let occupied=skyhooks::list(&resources.db,Some(system),None).await.unwrap();
    let planet=definitions.resources.planets.iter().find(|planet|(if reagents {
        !planet.reagents.is_empty() && planet.reagents.iter().all(|reagent|reagent.secured_capacity>=7 && reagent.unsecured_capacity>=11)
    } else {planet.reagents.is_empty() && planet.workforce>0})
        && !occupied.iter().any(|row|row.planet_id==planet.planet)
        && resources.sde.map.celestial(planet.planet).is_some_and(|body|body.solar_system_id==Some(system)))
        .expect("a resource planet with room for the complete initial orbital");
    let planet_id=planet.planet;
    let reagent_types:Vec<_>=planet.reagents.iter().map(|reagent|reagent.type_id).collect();
    let body=resources.sde.map.celestial(planet_id).unwrap();
    let radius=f64::from(resources.sde.celestial_radius(body));
    let body_radius=resources.sde.types.get(TYPE_SKYHOOK).unwrap().radius.unwrap();
    let placed=[body.x.unwrap()+radius+rules.orbit_min_clearance_m.max(radius*rules.orbit_radius_fraction)+body_radius,body.y.unwrap(),body.z.unwrap()];
    let silo_offset=resources.sde.graphic_locations.get(TYPE_SKYHOOK).iter()
        .find(|locator|locator.name.as_deref()==Some("siloPlacement")).expect("real silo locator").position;
    let silo_position=crate::space::add(placed,silo_offset);
    let fit=crate::services::fit::Fit::for_space_type(resources.sde.clone(),TYPE_SKYHOOK,Vec::new());
    let max_armor=fit.dogma.value(infinity_dogma::Key::Ship,ATTR_ARMOR_HP);
    let max_hull=fit.dogma.value(infinity_dogma::Key::Ship,ATTR_STRUCTURE_HP);
    let max_shield=fit.dogma.value(infinity_dogma::Key::Ship,ATTR_SHIELD_CAPACITY);
    assert!(max_armor.is_finite() && max_armor>0.0 && max_hull.is_finite() && max_hull>1.0);
    let now=infinity_core::time::filetime_now();
    let repair_at=if matches!(initial,InitialHull::RepairDue) {now-1} else {now+service::deadlines::REPAIR_SECONDS*FILETIME_SECOND};
    let settled_at=repair_at-service::deadlines::REPAIR_SECONDS*FILETIME_SECOND;
    let activate_seconds=resources.sde.space_components.skyhook(TYPE_SKYHOOK).unwrap().activate_seconds;
    let character=f.ids.characters[0];
    let record_access_group=f.access_group_recorder();
    let row=resources.db.transaction(|tx,_:&mut ()| {
        let (rules,reagent_types,content_version,definitions_version)=(rules.clone(),reagent_types.clone(),policy.version().to_owned(),definitions.package_version());
        let record_access_group=record_access_group.clone();
        Box::pin(async move {
            let item_id=items::creation::positioned(tx,TYPE_SKYHOOK,corporation,system,placed).await.map_err(db_err)?;
            let silo_id=if reagents {Some(items::creation::positioned(tx,TYPE_REAGENT_SILO,corporation,system,silo_position).await.map_err(db_err)?)}else{None};
            let take_acl=if runtime_ready {
                let group=infinity_storage::dao::access_groups::create(tx,character,"orbital-runtime","").await.map_err(db_err)?;
                infinity_storage::dao::access_groups::set_member(tx,group.group_id,character,infinity_social::access_groups::ADMIN).await.map_err(db_err)?;
                record_access_group(group.group_id).map_err(db_err)?;
                Some(group.group_id)
            }else{None};
            let row=skyhooks::SkyhookRow {item_id,silo_id,system_id:system,planet_id,corporation_id:corporation,alliance_id:alliance,take_acl,
                active:true,state:if runtime_ready {"shield_vulnerable"}else{"hull_vulnerable"}.into(),revision:0,content_version,definitions_version,settled_at,
                deployed_at:history_base.unwrap_or(settled_at)-(activate_seconds+service::deadlines::REINFORCE_SECONDS+1)*FILETIME_SECOND,activation_at:None,
                reinforced_until:None,repair_at:(!runtime_ready).then_some(repair_at),
                window_start:None,window_end:None,window_generation:0,window_announced:false,window_open:false,
                link_character:None,link_ship:None,link_started:None,link_complete:None,link_alerts:0,
                shield:if runtime_ready {1.0}else{0.0},armor:if runtime_ready {1.0}else{0.0},hull:if runtime_ready {1.0}else{1.0/max_hull},silo_shield:1.0,x:placed[0],y:placed[1],z:placed[2]};
            skyhooks::insert(tx,&row).await.map_err(db_err)?;
            assert!(skyhooks::settings::save(tx,&service::settings::defaults(item_id,&rules,take_acl)).await.map_err(db_err)?);
            for type_id in reagent_types {
                skyhooks::save_stock(tx,&skyhooks::StockRow {item_id,type_id,secure:7,surplus:11,phase:0,split_phase:0,
                    credit_num:0,credit_den:1,secure_credit_num:0,secure_credit_den:1}).await.map_err(db_err)?;
            }
            assert_eq!(items::dogma::save_conditions(tx,system,&[ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE],
                &[(item_id,if runtime_ready {[max_shield,0.0,0.0]}else{[0.0,max_armor,max_hull-1.0]},settled_at)]).await.map_err(db_err)?,vec![item_id]);
            service::deadlines::schedule(tx,&row).await?;
            Ok::<_,infinity_service::call::CallError>(row)
        })
    },|row,()|async move {Ok(row)}).await.unwrap();
    // Deliberately no recovery::publish or actor install: the caller restores
    // this complete initial snapshot through the normal startup path.
    (resources,row.item_id)
}

/// A fresh test connection owns its receiver across the real gateway request,
/// publication and notice consumer. Runtime's earlier connection has ended.
/// Return the source guard so full and short callers retain their own lifetime.
pub(super) async fn publish_definitions(f:&Fixture,resources:&Resources,item:i64)->super::resources::Restore {
    use crate::gateway::{self,message};
    use prost_reflect::{DynamicMessage,ReflectMessage,Value};
    let online=online(f,0);
    let gateway=gateway::Gateway::new(resources.db.clone(),resources.world.clone(),std::sync::Arc::new(infinity_config::Config::default()));
    let mut request=message::named(gateway::skyhooks::GET).unwrap();
    message::sequential(&mut request,"skyhook",u64::try_from(item).unwrap()).unwrap();
    let assert_response=|response:infinity_wire::protocol::Response,expected:&crate::lua::content::sov_infrastructure::Definitions| {
        assert_eq!(response.status_code,200,"real post-runtime GetSkyhook: {}",response.status_message);
        let payload=response.payload.unwrap();
        let row=DynamicMessage::decode(message::response_for(gateway::skyhooks::GET).unwrap().descriptor(),payload.value.as_slice()).unwrap();
        let id=row.get_field_by_name("skyhook").unwrap();
        assert_eq!(id.as_message().unwrap().get_field_by_name("sequential").unwrap().as_u64(),Some(u64::try_from(item).unwrap()));
        let version=row.get_field_by_name("planet_resources_definitions_version").unwrap();
        let version=version.as_message().unwrap();
        for (field,value) in [("major",expected.major),("minor",expected.minor),("patch",expected.patch)] {
            assert_eq!(version.get_field_by_name(field).unwrap().as_u32(),Some(value));
        }
        assert_eq!(version.get_field_by_name("build_tags").unwrap().as_list().unwrap(),&vec![Value::String(expected.digest.clone())]);
        assert!(version.get_field_by_name("prerelease_tags").unwrap().as_list().unwrap().is_empty());
    };
    let current=service::production::current().unwrap();
    assert_response(gateway::sov_resources::tests::send(&gateway,&request,f.ids.account,f.ids.characters[0]).await,&current);
    let (restore,original)=super::resources::resource_source();
    let mut notices=gateway::tests::notice_stream(&resources.world,[9;16],f.ids.characters[0],128);
    restore.publish_next(&original).await;
    let current=service::production::current().unwrap();
    assert_eq!(current.major,2);
    let system=f.identity(0).system_id.unwrap();
    for row in skyhooks::list(&resources.db,Some(system),None).await.unwrap() {
        assert_eq!(row.definitions_version,current.package_version());
        for stock in skyhooks::stocks(&resources.db,row.item_id).await.unwrap() {
            assert_eq!(stock.phase,0);assert!(stock.credit_num<stock.credit_den);
        }
    }
    assert_response(gateway::sov_resources::tests::send(&gateway,&request,f.ids.account,f.ids.characters[0]).await,&current);
    let mut definitions_notices=0;
    while let Ok(frame)=notices.rx.try_recv() {
        let (_,notice)=gateway::tests::decode_notice(&frame);
        if notice.descriptor().full_name()=="eve_public.sovereignty.skyhook.api.ReagentDefinitionsNotice" {
            let version=notice.get_field_by_name("planet_resources_definitions_version").unwrap().as_message().unwrap().clone();
            assert_eq!(version.get_field_by_name("major").unwrap().as_u32(),Some(2));
            definitions_notices+=1;
        }
    }
    assert!(definitions_notices>0,"actual publication must send current reagent definitions to online subscribers");
    gateway::skyhooks::tests::player_reads(&gateway,f.ids.account,f.ids.characters[0],item,f.ids.corps[0],system).await;
    drop(online);
    restore
}

/// Establish the same real surviving owner and pilot used by the existing
/// disabled-process child, without changing any clock or persisted lifecycle.
pub(super) async fn transfer_to_restart_owner(f:&Fixture,resources:&Resources,item:i64) {
    service::ownership::transfer(resources.clone(),f.identity(0),item,f.ids.corps[0],f.ids.corps[1]).await.unwrap();
    super::skyhook_runtime::berth(f,resources,item,1,false).await;
    resources.world.flush_positions().await.unwrap();
}
