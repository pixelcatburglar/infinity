//! Lawful heavy-assault/light missiles and shield sustain for three-room flows.
//! Mirrors godma.py Activate through the shared bound dogmaIM consumer; SDE
//! module effects, prerequisite skills and ordinary fitting own all values.
//! No condition overrides, free capacitor, or combat-target stop ownership.
use std::{sync::{Arc, atomic::Ordering}, time::Duration};
use infinity_sde::Sde;
use infinity_service::call::{CallError, db_err};
use infinity_storage::{Executor, dao::{items, skills::training}};
use crate::{client::Client, services::{effects::{lifecycle, registry, EffectKind}, tests::fixture::{combat, skills}}};
use marshal::Value;

fn booster_name(mode: i64) -> &'static str {
    if mode==1 {"Gist X-Type Large Shield Booster"}else{"Gistii A-Type Small Shield Booster"}
}

async fn train(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64, mode: i64,
    fitting_types: &[i32]) -> Result<(),CallError> {
    let mut types: Vec<_>=["Shield Operation","Shield Compensation","Shield Management",
        "Capacitor Management","Capacitor Systems Operation","Power Grid Management","CPU Management",
        "Weapon Upgrades","Missile Launcher Operation","Rapid Launch","Warhead Upgrades",
        "Missile Bombardment","Missile Projection","Guided Missile Precision",
        "Target Navigation Prediction","Signature Focusing"]
        .into_iter().map(|name|combat::named(sde,name)).collect();
    let specialized: &[&str]=match mode {
        1=>&["Heavy Assault Cruisers","Caldari Cruiser","Heavy Assault Missiles"],
        2=>&["Assault Frigates","Caldari Frigate","Light Missiles","Light Missile Specialization"],
        3=>&["Interdictors","Caldari Destroyer","Light Missiles","Light Missile Specialization"],
        _=>panic!("ordinary mode"),
    };
    types.extend(specialized.iter().map(|name|combat::named(sde,name)));
    let mut prerequisites=fitting_types.to_vec();
    prerequisites.extend_from_slice(&types);
    let plan=skills::fixture_skills(sde,&prerequisites).expect("real sustain skill prerequisites").into_iter()
        .map(|(id,level,points)|(id,(Some(level),points))).collect();
    training::write_skills(ex,owner,&plan).await.map_err(db_err)?;
    // Train before any fitting load, so ordinary CPU/PG admission sees level V.
    for skill in types {
        let rank=infinity_social::skills::training::skill_type(sde,skill).rank;
        training::set_level(ex,owner,skill,5,infinity_social::skills::formulas::sp_for_level(rank,5)).await.map_err(db_err)?;
    }
    Ok(())
}

pub(super) async fn equip(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64, ship: i64,
    mode: i64) -> Result<combat::Loadout,CallError> {
    use infinity_core::consts::dogma::ATTR_CAPACITY;
    let weapon=combat::named(sde,if mode==1 {"Heavy Assault Missile Launcher II"}else{"Light Missile Launcher II"});
    let ammunition=combat::named(sde,if mode==1 {"Caldari Navy Scourge Heavy Assault Missile"}else{"Caldari Navy Scourge Light Missile"});
    assert!(crate::services::combat::targeting_charges::compatible_charge(sde,weapon,ammunition));
    let mut support=vec![combat::named(sde,"Federation Navy Stasis Webifier")];
    if mode==1 { support.push(combat::named(sde,"Target Painter I")); }
    let mut passive=vec![combat::named(sde,booster_name(mode)),
        combat::named(sde,"EM Shield Amplifier II"),
        combat::named(sde,"Cap Recharger II"),
        combat::named(sde,"Caldari Navy Ballistic Control System")];
    if mode==1 {
        passive.extend([combat::named(sde,"Capacitor Power Relay II");2]);
    }else{
        passive.push(combat::named(sde,"Republic Fleet Small Cap Battery"));
        if mode==2 { passive.push(combat::named(sde,"Capacitor Power Relay II")); }
    }
    let hull=items::inventory::type_id(ex,ship).await.map_err(db_err)?.expect("fixture hull");
    let mut types=vec![hull,weapon,ammunition];
    types.extend_from_slice(&support);
    types.extend_from_slice(&passive);
    train(ex,sde,owner,mode,&types).await?;
    let data=sde.types.get(weapon).unwrap();
    let capacity=data.capacity.unwrap_or(0.0).max(data.attribute(ATTR_CAPACITY).unwrap_or(0.0));
    let volume=sde.types.get(ammunition).unwrap().volume.expect("real ammunition volume");
    assert!(capacity.is_finite()&&capacity>0.0&&volume.is_finite()&&volume>0.0);
    let magazine=(capacity/volume+1e-6).floor() as i64;
    assert!(magazine>0);
    if mode==1 { assert_eq!(magazine,66,"real heavy-assault launcher magazine"); }
    else { assert_eq!(magazine,53,"real light missile launcher magazine"); }
    let mut effects=sde.types.effects(weapon).iter().filter(|effect|
        matches!(registry::kind(sde,effect.effect_id),Some(EffectKind::Missile)));
    let effect=effects.next().expect("real weapon effect").effect_id;
    assert!(effects.next().is_none(),"one weapon effect");
    let mut loadout=combat::Loadout {weapons:Vec::new(),support:Vec::new()};
    for _ in 0..match mode {1=>6,2=>4,3=>7,_=>panic!("ordinary mode")} {
        let module=combat::equip_type(ex,sde,owner,ship,None,weapon,&types).await?;
        let flag=items::fit::modules(ex,ship).await.map_err(db_err)?.into_iter()
            .find(|row|row.item_id==module).unwrap().flag_id;
        assert!(items::combat::apply_loads(ex,ship,&[(module,flag,ammunition,magazine,0,None)]).await.map_err(db_err)?);
        loadout.weapons.push((module,effect));
    }
    for type_id in support {
        let module=combat::equip_type(ex,sde,owner,ship,None,type_id,&types).await?;
        let mut effects=sde.types.effects(type_id).iter().filter(|effect|
            matches!(registry::kind(sde,effect.effect_id),Some(EffectKind::Projected {..})));
        let effect=effects.next().expect("real support effect").effect_id;
        assert!(effects.next().is_none(),"one support effect");
        loadout.support.push((module,effect));
    }
    for type_id in passive {
        combat::equip_type(ex,sde,owner,ship,None,type_id,&types).await?;
    }
    Ok(loadout)
}

pub(in crate::services::abyssal::tests) async fn repair_module(client: &Client, mode: i64) -> (i64,i32) {
    let ship=client.session.int("shipid").unwrap();
    let type_id=combat::named(&client.sde,booster_name(mode));
    let modules=items::fit::modules(&client.db,ship).await.unwrap();
    let module=modules.iter().find(|module|module.type_id==type_id).expect("lawfully fitted shield booster").item_id;
    let mut effects=client.sde.types.effects(type_id).iter().filter(|effect|
        matches!(registry::kind(&client.sde,effect.effect_id),Some(EffectKind::LocalRepair {layer:0,..})));
    let effect=effects.next().expect("real SDE local shield repair effect").effect_id;
    assert!(effects.next().is_none(),"one local shield repair effect");
    (module,effect)
}

pub(in crate::services::abyssal::tests) async fn start(client: &mut Client, mode: i64) {
    Box::pin(async move {
    let ship=client.session.int("shipid").unwrap();
    let owner=client.session.int("charid").unwrap();
    let system=client.session.int("solarsystemid").unwrap();
    let (module,effect)=repair_module(client,mode).await;
    let name=client.sde.dogma.effect(effect).unwrap().name.clone().unwrap();
    // A system boundary can leave the old, stopped generation awaiting its
    // normal cycle retirement. Never mistake it for a live new-room cycle or
    // issue Activate while admission would merely acknowledge that old record.
    tokio::time::timeout(Duration::from_secs(30),async {
        loop {
            match lifecycle::activation_generation(module,owner) {
                Some(generation) if !generation.load(Ordering::Relaxed)
                    && lifecycle::activation_current(module,owner,&generation) => return,
                Some(_) => {assert!(client.world.after(system,100).await);}
                None => break,
            }
        }
        combat::dogma(client,"Activate",&[Value::Int(module),Value::str(&name),Value::Int(ship),Value::Int(1000)])
            .await.expect("ordinary paid self-target shield repair activation");
    }).await.expect("departed shield cycle retires before new-room activation");
    }).await
}
