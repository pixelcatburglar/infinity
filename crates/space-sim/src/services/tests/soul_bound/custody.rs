//! Real loaded-charge and scanner-probe custody within the inventory scene.
use super::*;
use infinity_core::consts::{FLAG_CARGO,CATEGORY_CHARGE,GROUP_CAPACITOR_BOOSTER_CHARGE,GROUP_SCANNER_PROBE,dogma::{ATTR_CAPACITY,EFFECT_FUELED_SHIELD_BOOSTING,EFFECT_USE_MISSILES}};
use crate::services::effects::tests::fixture as effects;

pub(super) async fn roundtrips(db: &Db,sde: &std::sync::Arc<infinity_sde::Sde>) {
    let ancillary=sde.types.iter().find(|m| m.published==Some(true) && m.effects().iter().any(|e| e.effect_id==EFFECT_FUELED_SHIELD_BOOSTING)).unwrap();
    let capacity=ancillary.capacity.unwrap_or(0.0).max(ancillary.attribute(ATTR_CAPACITY).unwrap_or(0.0));
    let ammo=sde.types.iter().filter(|t| t.published==Some(true) && t.category_id==Some(CATEGORY_CHARGE) && t.group_id==Some(GROUP_CAPACITOR_BOOSTER_CHARGE) && crate::services::combat::targeting_charges::compatible_charge(sde,ancillary.type_id,t.type_id) && t.volume.is_some_and(|v| v>0.0 && 2.0*v<=capacity)).min_by(|a,b| a.volume.unwrap().total_cmp(&b.volume.unwrap())).unwrap().type_id;
    let duration=sde.dogma.effect(EFFECT_FUELED_SHIELD_BOOSTING).unwrap().duration_attribute_id.unwrap();
    let original=ancillary.attribute(duration).unwrap();
    let mut space=effects::in_space(db,sde,ancillary.type_id,EFFECT_FUELED_SHIELD_BOOSTING,&[(duration,original)],&[],None,None).await;
    let (owner,ship,module)=(space.fixture.character,space.fixture.ship,space.module);
    let ordinary=transfers::insert(db,ammo,owner,ship,FLAG_CARGO,1).await.unwrap();
    let bound=transfers::insert(db,ammo,owner,ship,FLAG_CARGO,2).await.unwrap();
    space.client.login.role=ROLE_GML;
    bind(&mut space.client,bound).await;
    let plain=Value::Dict(vec![]);
    load(&mut space,bound).await;
    let loaded=infinity_storage::dao::items::charges::all(db,ship).await.unwrap().pop().unwrap();
    assert_eq!((loaded.quantity,loaded.binding_owner),(2,Some(owner)));
    let name=effects::effect_name(sde,EFFECT_FUELED_SHIELD_BOOSTING);
    rpc(&mut space.client,"dogmaIM","Activate",&[Value::Int(module),Value::str(&name),Value::None,Value::Int(1)],&plain,None).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15),async {
        while crate::services::combat::state().active.contains_key(&module) {
            assert!(space.client.world.after(space.system,100).await);
        }
    }).await.expect("single charged cycle did not retire");
    space.client.world.flush_positions().await.unwrap();
    // Successful snapshot persistence alone is not actor-readiness proof.
    // Wait for all real loaded/cycle-cargo obligations to retire before unloading.
    tokio::time::timeout(std::time::Duration::from_secs(15),async {
        while space.client.world.with(space.system,move |s| s.has_loaded_obligations(ship)).await.unwrap() {
            assert!(space.client.world.after(space.system,100).await);
        }
    }).await.expect("charged snapshot did not release the resident hold");
    let remaining=infinity_storage::dao::items::charges::all(db,ship).await.unwrap().pop().unwrap();
    assert_eq!((remaining.quantity,remaining.binding_owner),(1,Some(owner)));
    rpc(&mut space.client,"dogmaIM","UnloadAmmo",&[Value::Int(ship),Value::Int(module),Value::Int(ship)],&plain,None).await.unwrap();
    assert!(infinity_storage::dao::items::charges::loaded(db,ship,fixture_flag(db,module).await).await.unwrap().is_none());
    let bound_rows=db.query("SELECT i.item_id,i.quantity FROM game.items i JOIN game.item_soul_bindings b USING(item_id) WHERE owner_id=$1 AND type_id=$2 AND bound_owner_id=$1",&[&owner,&ammo]).await.unwrap();
    assert_eq!(bound_rows.iter().map(|r| r.get::<_,i64>("quantity")).sum::<i64>(),1);
    assert_eq!((binding(db,ordinary).await,quantity(db,ordinary).await),(None,1));
    // Same type, different identity replaces rather than merging the magazine.
    let source=bound_rows[0].get::<_,i64>("item_id");
    load(&mut space,source).await;
    load(&mut space,ordinary).await;
    let replaced=infinity_storage::dao::items::charges::all(db,ship).await.unwrap().pop().unwrap();
    assert_eq!((replaced.quantity,replaced.binding_owner),(1,None));
    assert_eq!(db.query_one("SELECT COALESCE(sum(i.quantity),0)::bigint AS n FROM game.items i JOIN game.item_soul_bindings b USING(item_id) WHERE owner_id=$1 AND type_id=$2",&[&owner,&ammo]).await.unwrap().get::<_,i64>("n"),1);
    effects::teardown(db,space).await;
    probes(db,sde).await;
}
async fn fixture_flag(db: &Db,module: i64) -> i32 { db.query_one("SELECT flag_id FROM game.items WHERE item_id=$1",&[&module]).await.unwrap().get("flag_id") }
async fn load(space: &mut effects::InSpace,source: i64) {
    let plain=Value::Dict(vec![]);
    let ship=space.fixture.ship;
    rpc(&mut space.client,"dogmaIM","LoadAmmo",&[Value::Int(ship),Value::Int(space.module),Value::list([Value::Int(source)]),Value::Int(ship)],&plain,None).await.unwrap();
    let module=space.module;
    // Missing or nonpositive reload attributes use the production 10s fallback.
    // Its deadline defers asynchronous settlement, so elapsed time is not proof
    // that the magazine has reached the resident actor.
    tokio::time::timeout(std::time::Duration::from_secs(75),async {
        loop {
            assert!(space.client.world.after(space.system,200).await);
            let loaded=space.client.world.with(space.system,move |s| s.loaded_effective(ship,module)).await.flatten();
            if loaded.is_some() && !crate::services::combat::state().reloading.contains_key(&module) { break; }
        }
    }).await.expect("real reload did not publish the resident magazine");
}
async fn probes(db: &Db,sde: &std::sync::Arc<infinity_sde::Sde>) {
    const GROUP_SCAN_PROBE_LAUNCHER: i32 = 481;
    let launcher=sde.types.iter().find(|m| m.published==Some(true) && m.group_id==Some(GROUP_SCAN_PROBE_LAUNCHER) && m.effects().iter().any(|e| e.effect_id==EFFECT_USE_MISSILES)).unwrap();
    let capacity=launcher.capacity.unwrap_or(0.0).max(launcher.attribute(ATTR_CAPACITY).unwrap_or(0.0));
    let probe=sde.types.iter().find(|t| t.published==Some(true) && t.group_id==Some(GROUP_SCANNER_PROBE) && crate::services::combat::targeting_charges::compatible_charge(sde,launcher.type_id,t.type_id) && t.volume.is_some_and(|v| v>0.0 && 2.0*v<=capacity)).unwrap().type_id;
    let duration=sde.dogma.effect(EFFECT_USE_MISSILES).unwrap().duration_attribute_id.unwrap();
    let mut space=effects::in_space(db,sde,launcher.type_id,EFFECT_USE_MISSILES,&[(duration,launcher.attribute(duration).unwrap())],&[],None,None).await;
    let (owner,ship,module)=(space.fixture.character,space.fixture.ship,space.module);
    let bound=transfers::insert(db,probe,owner,ship,FLAG_CARGO,2).await.unwrap();
    let ordinary=transfers::insert(db,probe,owner,ship,FLAG_CARGO,1).await.unwrap();
    space.client.login.role=ROLE_GML;
    bind(&mut space.client,bound).await;
    load(&mut space,bound).await;
    space.client.outbox.clear();
    let plain=Value::Dict(vec![]);
    rpc(&mut space.client,"dogmaIM","LaunchProbes",&[Value::Int(module),Value::Int(1)],&plain,None).await.unwrap();
    let ids=space.client.outbox.iter().filter(|packet| matches!(&packet.destination,infinity_wire::macho::Address::Broadcast{broadcast_id,..} if broadcast_id.as_text().as_deref()==Some("OnNewProbe"))).map(|packet| {
        let payload=marshal::loads(packet.body[0].items().unwrap()[1].as_bytes().unwrap()).unwrap();
        infinity_economy::contracts::field(&payload.items().unwrap()[1].items().unwrap()[0],"probeID").and_then(Value::as_int).unwrap()
    }).collect::<Vec<_>>();
    assert_eq!(ids.len(),1);
    let params=Value::Int(space.system);
    assert_eq!(rpc(&mut space.client,"scanMgr","RecoverProbes",&[Value::list(ids.iter().map(|&id| Value::Int(id)))],&plain,Some(&params)).await.unwrap(),Value::list(ids.iter().map(|&id| Value::Int(id))));
    assert_eq!(db.query_one("SELECT COALESCE(sum(i.quantity),0)::bigint AS n FROM game.items i JOIN game.item_soul_bindings b USING(item_id) WHERE owner_id=$1 AND type_id=$2",&[&owner,&probe]).await.unwrap().get::<_,i64>("n"),1);
    assert_eq!((quantity(db,ordinary).await,binding(db,ordinary).await),(1,None));
    effects::teardown(db,space).await;
}
