//! Installed upgrades consume the same committed post-den workforce projection.
//! The initial claim is shared; fuel and installation use production operations.
use super::Fixture;
use crate::services::{skyhooks,sov_upgrades::{self as upgrades,model::{Resources,UpgradeConfiguration,ONLINE,LOW}}};
use infinity_storage::dao::{items,sov_upgrades as dao};
use infinity_core::consts::FLAG_CARGO;
fn resources(f:&Fixture)->Resources {Resources {db:f.resources.db.clone(),sde:f.resources.sde.clone(),world:f.resources.world.clone()}}
pub(super) async fn install(f:&Fixture,hub:i64,hook:&infinity_storage::dao::skyhooks::SkyhookRow,client:&mut crate::client::Client)->i64 {
    let definitions=skyhooks::production::current().unwrap();
    let (_,workforce)=skyhooks::queries::local_harvest(&f.resources.db,hook.system_id,&definitions).await.unwrap();
    let local_power=definitions.resources.stars.iter().filter(|r|f.resources.sde.map.celestial(r.star)
        .is_some_and(|c|c.solar_system_id==Some(hook.system_id))).map(|r|r.power).sum::<i64>()
        +skyhooks::queries::local_harvest(&f.resources.db,hook.system_id,&definitions).await.unwrap().0;
    let pin=crate::lua::content_policy("sov_upgrades").unwrap();
    let definition=pin.sov_upgrades().unwrap().upgrades.iter().filter(|d|d.workforce_required>0
        &&d.workforce_required<=workforce&&d.power_required<=local_power&&d.workforce_produced==0&&d.fuel.len()==1)
        .max_by_key(|d|d.workforce_required).expect("a real funded local workforce upgrade").clone();
    let position=super::super::super::fixture::star_position(&f.resources.sde,hook.system_id);
    super::session::place(f,client,hook.system_id,position).await;
    let identity=infinity_service::identity::Identity::from_session(&client.session);let ship=identity.ship_id.unwrap();
    let source=items::transfers::insert(&f.resources.db,definition.type_id,identity.char_id,ship,FLAG_CARGO,1).await.unwrap();
    let requirement=&definition.fuel[0];let amount=requirement.startup*4+requirement.per_hour*4;
    let fuel=items::transfers::insert(&f.resources.db,requirement.type_id,identity.char_id,ship,FLAG_CARGO,amount).await.unwrap();
    let acl=infinity_storage::dao::access_groups::create(&f.resources.db,identity.char_id,"den-upgrade-fuel","").await.unwrap();
    infinity_storage::dao::access_groups::set_member(&f.resources.db,acl.group_id,identity.char_id,infinity_social::access_groups::ADMIN).await.unwrap();
    f.access_group_recorder()(acl.group_id).unwrap();
    upgrades::fuel::set_access_group(resources(f),identity,hook.system_id,Some(acl.group_id)).await.unwrap();
    upgrades::fuel::add(resources(f),identity,hub,fuel,amount).await.unwrap();
    let installed=upgrades::operations::process_configuration(resources(f),identity,hub,vec![source],
        vec![UpgradeConfiguration {type_id:definition.type_id,online:true}]).await.unwrap();
    assert_eq!(installed.upgrades.len(),1);assert_eq!(installed.upgrades[0].power_state,ONLINE);
    workforce
}
pub(super) async fn assert_committed(f:&Fixture,hub:i64,hook:&infinity_storage::dao::skyhooks::SkyhookRow,before:i64) {
    let definitions=skyhooks::production::current().unwrap();
    let basis=definitions.resources.planets.iter().find(|r|r.planet==hook.planet_id).unwrap().workforce;
    let policy=super::service::production::current().unwrap();
    let debit=basis*policy.stages.last().unwrap().workforce_percent/100;
    let (_,after)=skyhooks::queries::local_harvest(&f.resources.db,hook.system_id,&definitions).await.unwrap();
    assert_eq!(after,before-debit);
    // No GetResources or upgrade query runs before these committed DAO reads.
    let infrastructure=dao::read(&f.resources.db,hub).await.unwrap().unwrap();
    assert_eq!(infrastructure.workforce,after,"GM transaction must reconcile the installed allocation before returning");
    let rows=dao::upgrades(&f.resources.db,hub).await.unwrap();assert_eq!(rows.len(),1);
    let pin=crate::lua::content_policy("sov_upgrades").unwrap();
    let demand=pin.sov_upgrades().unwrap().upgrades.iter().find(|r|r.type_id==rows[0].type_id).unwrap().workforce_required;
    assert_eq!(rows[0].power_state,if demand>after {LOW}else{ONLINE});
    assert_eq!(infrastructure.workforce_allocated,if demand>after {0}else{demand});
}
