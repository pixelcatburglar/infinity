//! Short real paid-cycle regression for same-system fixture positioning.
//! Stops before a capture endpoint; no claims, score edits or dirty-state injection.
use super::{near,placement};
use super::super::super::{fixture::Fixture,native,node_navigation};
use crate::services::{sovereignty::deploy::{self,DeployRequest},effects::registry::{self,EffectAttribute}};
use infinity_core::consts::{dogma::{EFFECT_ENTOSIS_LINK,ATTR_CONSUMPTION_QUANTITY},GROUP_SOLAR_SYSTEM};
use infinity_storage::dao::{items::loading::{self,ItemQuery},sovereignty::capture};
use marshal::Value;
use std::{sync::{Arc,atomic::AtomicBool},time::Duration};

#[derive(Debug)]
struct Snapshot {
    persistent:Option<u64>,combat:Option<u64>,resident:Option<u64>,live:bool,
    module:Option<(bool,bool)>,fuel:i64,loaded_obligations:bool,dirty:Vec<(i64,u64,u64)>,
    scoring:bool,
}
async fn snapshot(f:&Fixture,system:i64,activation:Arc<AtomicBool>)->Snapshot {
    let ship=f.ids.ships[0];let module=f.ids.modules[0];let fuel=f.ids.fuel[0];
    f.resources.world.with(system,move |actor| {
        let resident=actor.resident_fit(ship,move |fit,generation| {
            let effective=fit.cycle_cargo.carry().into_iter().find(|row|row.item_id==fuel).map_or(0,|row|row.quantity);
            (generation,fit.dogma.module_state(module),effective)
        });
        Snapshot {persistent:actor.persistent_generation(ship),combat:actor.combat_membership_generation(ship),
            resident:resident.as_ref().map(|row|row.0),module:resident.as_ref().and_then(|row|row.1),fuel:resident.map_or(0,|row|row.2),
            live:matches!(actor.combat_phase(ship),Some(crate::space::combat::CombatPhase::Live)),
            loaded_obligations:actor.has_loaded_obligations(ship),
            dirty:actor.capture_module_conditions(&[ship]).into_iter().map(|row|(row.row.module,row.generation,row.revision)).collect(),
            scoring:crate::space::sovereignty::links::cycle(actor,module,&activation).is_some_and(|cycle|cycle.scoring && crate::space::sovereignty::links::valid_paid(actor,&cycle))}
    }).await.unwrap()
}

pub(super) async fn run(f:&Fixture) {
    let r=&f.resources;let system=f.ids.systems[0];let module=f.ids.modules[0];
    let hub=deploy::deploy(r.clone(),f.identity(0),DeployRequest {source_item_id:f.ids.sources[0],quantity:1,whose_behalf:None}).await.unwrap().item_id;
    near(f,0,system,hub).await;
    let (mut client,_peer)=native::client(f,0,system).await;
    r.world.register_pilot(f.ids.characters[0],client.notify_tx.clone());
    node_navigation::lock_target(f,0,system,hub).await;
    let initial=loading::load_items(&r.db,ItemQuery::Id(f.ids.fuel[0])).await.unwrap().remove(0).quantity;
    let anchor=capture::read(&r.db,hub).await.unwrap().unwrap();
    let point=r.world.with(system,move |actor|actor.sample_position(hub).unwrap()).await.unwrap();
    let duration=node_navigation::begin_paid_capture(f,0,system,hub,&mut client,anchor.capture_time_seconds,0.0,
        [point[0]+1.0e8,point[1],point[2]]).await;
    let effect=registry::resolve(&r.sde,EFFECT_ENTOSIS_LINK).unwrap();
    let fit=crate::services::fit::Fit::load(&r.db,r.sde.clone(),f.ids.characters[0],f.ids.ships[0]).await.unwrap();
    let units=fit.dogma.value(infinity_dogma::Key::Module(module),ATTR_CONSUMPTION_QUANTITY).ceil() as i64;
    assert_eq!(fit.dogma.value(infinity_dogma::Key::Module(module),effect.attribute(EffectAttribute::Duration).unwrap()),duration);
    let activation=crate::services::combat::state().active.get(&module).unwrap().stop.clone();
    let before=snapshot(f,system,activation.clone()).await;
    assert!(before.live && before.scoring && before.module==Some((true,true)));
    assert!(before.persistent.is_some());assert_eq!(before.persistent,before.combat);assert_eq!(before.combat,before.resident);
    assert!(units>0 && before.fuel>0,"the real stocked fuel stack must remain in the resident cargo projection");
    assert!(before.fuel<=initial-2*units,"actual warmup and scoring cycles must already have paid real fuel");
    let ship=f.ids.ships[0];
    let position=r.world.with(system,move |actor|actor.sample_position(ship).unwrap()).await.unwrap();
    // Use the shared near path and a distinct coordinate without replacing the ship.
    near(f,0,system,hub).await;
    placement::place(f,0,system,[position[0],position[1]+1.0,position[2]]).await;
    let after=snapshot(f,system,activation.clone()).await;
    eprintln!("recon narrow relocation duration_ms={duration} units={units} initial_fuel={initial} before={before:?} after={after:?}; obligations/dirty are observed, never manufactured");
    assert_eq!((after.persistent,after.combat,after.resident),(before.persistent,before.combat,before.resident));
    assert!(after.live && after.scoring && after.module==Some((true,true)),"original paid module must remain usable on its original activation");
    assert!(after.fuel>0 && after.fuel<=before.fuel,"positioning must not drop or cold-seed paid fuel in the resident fit");
    eprintln!("recon narrow relocation observed obligations before={} after={} dirty_modules_before={:?} dirty_modules_after={:?}",
        before.loaded_obligations,after.loaded_obligations,before.dirty,after.dirty);
    let bind=Value::tuple([Value::Int(system),Value::Int(GROUP_SOLAR_SYSTEM)]);
    let name=r.sde.dogma.effect(EFFECT_ENTOSIS_LINK).unwrap().name.as_ref().unwrap();
    native::call(&mut client,"dogmaIM","Deactivate",&[Value::Int(module),Value::str(name)],true,Some(&bind),&Value::None).await.unwrap();
    tokio::time::timeout(Duration::from_secs_f64(infinity_core::time::ms_to_seconds(duration)+30.0),async {
        while crate::services::combat::state().active.contains_key(&module) {assert!(r.world.after(system,100).await);}
    }).await.expect("ordinary paid module stop deadline");
    client.leave_world().await.unwrap();
    let persisted=loading::load_items(&r.db,ItemQuery::Id(f.ids.fuel[0])).await.unwrap().first().map_or(0,|row|row.quantity);
    assert!(persisted<=after.fuel,"normal logout settles paid fuel, never restores the initial stock");
}
