//! One lawful siege fitting; immutable SDE, trained skills and ordinary reloads.
//! Budget observations use the same fitted dogma and missile application helper as fire.
use super::{Fixture,equipment};
use crate::services::{combat::ATTR_DAMAGE,effects::{self,EffectKind},fit::Fit};
use infinity_core::consts::{FLAG_CARGO,dogma::*};
use infinity_dogma::Key;
use infinity_service::call::{CallError,db_err};
use infinity_storage::{Executor,dao::{items,skills::training}};
use std::sync::Arc;

const SKILLS:&[&str]=&["CPU Management","Power Grid Management","Weapon Upgrades","Advanced Weapon Upgrades",
    "Missile Launcher Operation","Torpedoes","Torpedo Specialization","Rapid Launch","Warhead Upgrades",
    "Missile Bombardment","Missile Projection","Target Navigation Prediction","Guided Missile Precision","Caldari Battleship"];

pub(super) async fn fit(ex:&(impl Executor+?Sized),sde:&Arc<infinity_sde::Sde>,owner:i64,ship:i64)->Result<equipment::Loadout,CallError> {
    let launcher=equipment::named(sde,"Torpedo Launcher II");
    let ammunition=equipment::named(sde,"Caldari Navy Scourge Torpedo");
    let control=equipment::named(sde,"Ballistic Control System II");
    assert!(crate::services::combat::targeting_charges::compatible_charge(sde,launcher,ammunition));
    for name in SKILLS {
        let skill=equipment::named(sde,name);let rank=infinity_social::skills::training::skill_type(sde,skill).rank;
        training::set_level(ex,owner,skill,5,infinity_social::skills::formulas::sp_for_level(rank,5)).await.map_err(db_err)?;
    }
    let volume=sde.types.get(ammunition).unwrap().volume.unwrap();
    let data=sde.types.get(launcher).unwrap();
    let magazine=(data.capacity.unwrap_or(0.0).max(data.attribute(ATTR_CAPACITY).unwrap_or(0.0))/volume+1e-6).floor() as i64;
    assert_eq!(magazine,40,"real torpedo magazine, not arbitrary fixture ammunition");
    let effect=sde.types.get(launcher).unwrap().effects().iter().find(|row|
        matches!(effects::registry::kind(sde,row.effect_id),Some(EffectKind::Missile))).unwrap().effect_id;
    let mut loadout=equipment::Loadout {weapons:Vec::new(),support:Vec::new()};
    for _ in 0..7 {
        let module=equipment::equip_type(ex,sde,owner,ship,None,launcher,&[ammunition,control]).await?;
        let flag=items::fit::modules(ex,ship).await.map_err(db_err)?.into_iter().find(|row|row.item_id==module).unwrap().flag_id;
        assert!(items::combat::apply_loads(ex,ship,&[(module,flag,ammunition,magazine,0,None)]).await.map_err(db_err)?);
        loadout.weapons.push((module,effect));
    }
    for _ in 0..3 {equipment::equip_type(ex,sde,owner,ship,None,control,&[]).await?;}
    let loaded=Fit::load(ex,sde.clone(),owner,ship).await?;
    assert!(2000.0*volume<=loaded.dogma.value(Key::Ship,ATTR_CAPACITY));
    items::transfers::insert(ex,ammunition,owner,ship,FLAG_CARGO,2000).await.map_err(db_err)?;
    Ok(loadout)
}

pub(super) async fn audit(f:&Fixture,system:i64,ship:i64,target:i64,loadout:&equipment::Loadout,budget:u64) {
    let skills=infinity_service::skills::snapshot_at(&f.resources.db,&f.resources.sde,f.ids.characters[0],infinity_core::time::filetime_now()).await.unwrap();
    let trained:Vec<_>=SKILLS.iter().map(|name|(*name,skills.level(equipment::named(&f.resources.sde,name)))).collect();
    assert!(trained.iter().all(|(_,level)|*level==5),"the actual siege character retains the trained fitting and damage skills");
    let modules=items::fit::modules(&f.resources.db,ship).await.unwrap();
    assert!(modules.iter().all(|module|module.online),"every accepted siege fitting remains online at first fire");
    assert!(loadout.weapons.iter().all(|(id,_)|modules.iter().any(|module|module.item_id==*id)));
    let slots:Vec<_>=modules.iter().map(|module|(module.item_id,module.type_id,module.flag_id,module.online)).collect();
    assert_eq!(slots.len(),11,"seven launchers, three ballistic controls and the real remote repair module");
    let ids:Vec<_>=loadout.weapons.iter().map(|r|r.0).collect();
    let (max,remaining,tau,resonance,signature,range,launchers,cpu,power)=f.resources.world.with(system,move |s| {
        let condition=s.combat_condition_snapshot(target)?.single()?.clone();
        let (_,current)=s.combat_health_scalars(target)?;
        let ball=s.ball(target)?;let source=s.ball(ship)?;
        if ball.vel!=[0.0;3] {return None;}
        let range=crate::space::dist(source.pos,ball.pos);
        let signature=s.resident_fit(target,|fit,_|fit.dogma.value(Key::Ship,ATTR_SIGNATURE_RADIUS))?;
        let launchers=s.resident_fit(ship,|fit,_|ids.iter().map(|module| {
            let key=Key::Charge(*module);let dogma=&fit.dogma;
            let raw=ATTR_DAMAGE.map(|id|dogma.value(key,id)*dogma.value(Key::Char,ATTR_MISSILE_DAMAGE_MULTIPLIER).max(0.0));
            (raw,dogma.value(Key::Module(*module),ATTR_RATE_OF_FIRE),dogma.value(Key::Module(*module),ATTR_RELOAD_TIME),
                dogma.value(key,ATTR_AOE_CLOUD_SIZE),dogma.value(key,ATTR_AOE_VELOCITY),dogma.value(key,ATTR_AOE_DAMAGE_REDUCTION_FACTOR),
                dogma.value(key,ATTR_MAX_VELOCITY),dogma.value(key,ATTR_EXPLOSION_DELAY),s.loaded_effective(ship,*module))
        }).collect::<Vec<_>>())?;
        let (cpu,power)=s.resident_fit(ship,|fit,_|((fit.dogma.value(Key::Ship,ATTR_CPU_LOAD),fit.dogma.value(Key::Ship,ATTR_CPU_OUTPUT)),
            (fit.dogma.value(Key::Ship,ATTR_POWER_LOAD),fit.dogma.value(Key::Ship,ATTR_POWER_OUTPUT))))?;
        Some((condition.stats.max[0],current[0],condition.stats.shield_tau_ms,condition.stats.resonance[0],signature,range,launchers,cpu,power))
    }).await.flatten().expect("the live siege fitting and stationary den must be observable before first fire");
    assert_eq!(launchers.len(),7);assert!(cpu.0<=cpu.1&&power.0<=power.1);
    let mut dps=0.0;let mut supply=0;let mut flight=0.0_f64;
    for (raw,cycle,reload,cloud,velocity,drf,speed,lifetime,loaded) in &launchers {
        let (_,_,quantity,pending)=loaded.expect("each online fitted launcher starts with real loaded ammunition");
        assert_eq!(quantity,40);assert!(!pending);
        assert!(*cycle>0.0&&*reload>=0.0&&*speed>0.0&&*lifetime>0.0);
        assert!(range<speed*lifetime/1000.0,"real torpedoes must reach the den before expiry");
        let application=effects::weapons::missile_applied(signature,0.0,*cloud,*velocity,*drf);
        assert_eq!(application,1.0,"the actual stationary den receives full torpedo application");
        let damage=raw.iter().zip(resonance).map(|(raw,resist)|raw*resist).sum::<f64>()*application;
        dps+=damage/(cycle/1000.0+reload/1000.0/quantity as f64);
        supply+=quantity;flight=flight.max(range/speed);
    }
    // Shared recharge uses tau_ms/1000; its maximum is 2.5*capacity/tau.
    let peak=2.5*max/(tau/1000.0);let seconds=remaining/(dps-peak)+flight+20.0;
    eprintln!("den actual siege skills={trained:?} slots={slots:?} cpu={cpu:?} power={power:?} launchers={launchers:?} target_shield={remaining}/{max} tau_ms={tau} resonance={resonance:?} sig={signature} range={range} sustained_dps={dps} peak_regen={peak} conservative_seconds={seconds} fire_budget={budget}");
    assert!(seconds.is_finite()&&dps>peak&&seconds<(budget as f64)*0.95,"actual saved combat phase must fit its fire budget without changing max HP or damage");
    let ammunition=equipment::named(&f.resources.sde,"Caldari Navy Scourge Torpedo");
    let cargo=items::loading::load_items(&f.resources.db,items::loading::ItemQuery::Location(ship)).await.unwrap();
    supply+=cargo.iter().filter(|r|r.flag_id==FLAG_CARGO&&r.type_id==ammunition).map(|r|r.quantity).sum::<i64>();
    let needed=launchers.iter().map(|(_,cycle,_,_,_,_,_,_,_)|((budget as f64)/(cycle/1000.0)).ceil() as i64).sum::<i64>();
    assert!(supply>=needed,"real magazines and cargo cover the whole phase budget without free ammunition");
}
