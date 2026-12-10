//! Real TCP activation captures for independent original-client cache replay.
//! Mirrors godma.StateManager, clientDogmaLocation and michelle.Park. The shared
//! fixture/DAO owns rows; packet_capture owns framing, source custody and the
//! pre-action freeze. No notification is manufactured or re-injected here.
//! Native GUI rendering and weapon/absorption mathematics are separate tests.
use super::*;
use super::packet_capture::{Capture, Peer, Plan, Policy, WAIT};
use crate::services::tests::fixture::{ShipFixture, ShipItemSpec};
use infinity_core::consts::{CATEGORY_CHARGE, FLAG_CARGO, FLAG_HI_SLOT_FIRST, FLAG_MED_SLOT_FIRST};
use infinity_core::consts::dogma::*;
use infinity_dogma::Key;
use infinity_service::values::value_field;
use infinity_storage::dao::{items::dogma, skills::training};
use serde_json::{json, Value as Json};

mod fixture;
mod penetration;
use fixture::Rig;

const POLICY: Policy = Policy {
    directory: "SHIELD_ACTIVE_CAPTURE_DIR", source: "SHIELD_ACTIVE_SOURCE_RECEIPT",
    expectations: "SHIELD_ACTIVE_EXPECTATIONS_JSON",
    production_schema: "shield-active-production-capture-v1",
    expectations_schema: "shield-active-expectations-v1",
};
// Published SDE fixture types, also used by the existing active-attribute flow.
const HULL: i32 = 42126;
const GUN: i32 = 41142;
const TC: i32 = 15284;
const HARDENER: i32 = 2281;
const TRACKING_SCRIPT: i32 = 29001;
// SDE modifyActiveShieldResonancePostPercent.
const HARDENER_EFFECT: i32 = 5230;
const RESONANCES: [i32; 4] = [ATTR_SHIELD_EM_DAMAGE_RESONANCE, ATTR_SHIELD_THERMAL_DAMAGE_RESONANCE,
    ATTR_SHIELD_KINETIC_DAMAGE_RESONANCE, ATTR_SHIELD_EXPLOSIVE_DAMAGE_RESONANCE];
const TURRET: [i32; 3] = [ATTR_MAX_RANGE, ATTR_FALLOFF, ATTR_TRACKING_SPEED];

fn attribute(sde: &infinity_sde::Sde, name: &str) -> i32 {
    sde.dogma.attributes_by_name(name).next().expect("SDE attribute").attribute_id
}
fn close(actual: f64, expected: f64) {
    assert!((actual-expected).abs() <= 1e-8*expected.abs().max(1.0), "{actual} != {expected}");
}
fn instance(info: &Value, item: i64) -> &Value {
    let Value::Dict(rows)=info else { panic!("ShipGetInfo dictionary") };
    &rows.iter().find(|(key,_)|key.as_int()==Some(item)).expect("ShipGetInfo item").1
}
fn value(info: &Value, item: i64, attr: i32) -> f64 {
    let Value::Dict(rows)=value_field(instance(info,item),"attributes").unwrap() else { panic!("attribute dictionary") };
    rows.iter().find(|(key,_)|key.as_int()==Some(i64::from(attr))).unwrap().1.as_float().unwrap()
}
async fn rpc(peer: &mut Peer, capture: &mut Capture, id: &str, method: &str, args: Vec<Value>) -> Value {
    let packet=peer.request("dogmaIM",method,args,capture.call_id(id,peer.account),Some((id,capture))).await;
    marshal::loads(packet.body[0].as_bytes().unwrap()).unwrap()
}
fn effect_seen(peer: &Peer, from: usize, module: i64, effect: i32, start: i64) -> bool {
    peer.notices[from..].iter().any(|(name,args)| name=="OnGodmaShipEffect"
        && args[0].as_int()==Some(module) && args[1].as_int()==Some(i64::from(effect)) && args[3].as_int()==Some(start))
}
async fn until(peer: &mut Peer, capture: &mut Capture, predicate: impl Fn(&Peer)->bool) {
    tokio::time::timeout(WAIT,async {
        while !predicate(peer) { peer.read(Some(&mut *capture)).await.expect("EOF before module evidence"); }
    }).await.expect("missing actual module notification");
}
fn changes(peer: &Peer, from: usize) -> Vec<&[Value]> {
    peer.notices[from..].iter().filter(|(n,_)|n=="OnModuleAttributeChanges")
        .flat_map(|(_,a)|a[0].items().unwrap().iter().map(|r|r.items().unwrap())).collect()
}
fn assert_attributes(peer: &Peer, from: usize, item: i64, attrs: &[i32], expected: &[f64]) {
    let rows=changes(peer,from);
    for (&attr,&want) in attrs.iter().zip(expected) {
        let row=rows.iter().rev().find(|r|r[2].as_int()==Some(item) && r[3].as_int()==Some(i64::from(attr)))
            .expect("missing real effective attribute notification");
        close(row[5].as_float().unwrap(),want);
    }
}

async fn scenario(scenario: &'static str, exact: &str, module_type: i32, effect: i32, script: Option<i32>) {
    let rig=Rig::new(module_type,effect,script).await;
    let result=crate::tests::catch_scenario(async {
        let mut peer=rig.login().await;
        let module=rig.ship.items[0];
        let ship=rig.ship.ship;
        let gun=rig.ship.items[1];
        let repair=matches!(effect,EFFECT_SHIELD_BOOSTING|EFFECT_FUELED_SHIELD_BOOSTING);
        let attrs: Vec<i32>=if repair { vec![ATTR_SHIELD_CHARGE] } else if effect==HARDENER_EFFECT { RESONANCES.to_vec() } else { TURRET.to_vec() };
        let item=if effect==EFFECT_GUNNERY_MAX_RANGE_FALLOFF_TRACKING_SPEED_BONUS { gun } else { rig.ship.ship };
        // Only the inactive baseline and effective source operands are read here.
        // Never activate an evaluator to manufacture the active expected result.
        let fit=crate::services::fit::Fit::load_in_space(&rig.db,&rig.world,rig.system,rig.ship.character,rig.ship.ship).await.unwrap();
        let key=if item==gun { Key::Module(gun) } else { Key::Ship };
        let baseline: Vec<f64>=attrs.iter().map(|&a|fit.dogma.value(key,a)).collect();
        let bonus_names=["maxRangeBonus","falloffBonus","trackingSpeedBonus"];
        let expected: Vec<f64>=if repair { vec![] } else { attrs.iter().enumerate().map(|(i,&attr)| {
            let modifying=if effect==HARDENER_EFFECT {
                let modifier=rig.sde.dogma.effect(effect).unwrap().modifiers().iter()
                    .find(|m|m.domain=="shipID" && m.modified==attr).expect("shield PostPercent modifier");
                assert_eq!(modifier.op,operations::OP_POST_PERCENT);
                modifier.modifying
            } else { attribute(&rig.sde,bonus_names[i]) };
            let mut bonus=fit.dogma.value(Key::Module(module),modifying);
            if let Some(script)=script {
                let script_bonus=attribute(&rig.sde,&format!("{}Bonus",bonus_names[i]));
                bonus*=1.0+rig.sde.types.get(script).unwrap().attribute(script_bonus).unwrap_or(0.0)/100.0;
            }
            baseline[i]*(1.0+bonus/100.0)
        }).collect() };
        let changed_attrs: Vec<i32>=if repair { vec![ATTR_SHIELD_CHARGE] } else {
            attrs.iter().zip(&expected).zip(&baseline).filter(|((_,a),b)|(*a-*b).abs()>1e-9)
                .map(|((&attr,_),_)|attr).collect()
        };
        let amount=fit.dogma.value(Key::Module(module),ATTR_SHIELD_BONUS);
        let penetration=(effect==HARDENER_EFFECT).then(||penetration::Penetration::freeze(&fit));
        let contract=json!({"character":rig.ship.character,"ship":rig.ship.ship,"module":module,
            "module_type":module_type,"effect":effect,"script":script,"item":item,"attributes":attrs,
            "charge_type":rig.charge,"initial_charge_quantity":if rig.charge.is_some() { 1 } else { 0 },
            "baseline":baseline,"active":expected,"repair_amount":amount,"repair":repair,
            "shield_capacity":fit.dogma.value(Key::Ship,ATTR_SHIELD_CAPACITY),
            "penetration":penetration.as_ref().map(|p|&p.oracle),
            "required_notifications":if repair || penetration.is_some() { vec!["OnGodmaShipEffect","OnModuleAttributeChanges","OnDamageStateChange"] }
                else { vec!["OnGodmaShipEffect","OnModuleAttributeChanges"] }});
        let fx=rig.sde.dogma.effect(effect).unwrap().name.clone().unwrap();
        let activation=vec![Value::Int(module),Value::str(&fx),Value::None,Value::Int(100)];
        let stop=vec![Value::Int(module),Value::str(&fx)];
        let mut plan=Plan::new();
        plan.state("before-action",peer.account,contract.clone());
        if rig.charge.is_some() {
            plan.exchange("load",peer.account,"dogmaIM","LoadAmmo",json!([rig.ship.ship,[module],[rig.ship.items[2]],rig.ship.ship]));
        }
        for (id,method,args) in [("baseline","ShipGetInfo",vec![]),("activate","Activate",activation.clone()),
            ("active","ShipGetInfo",vec![]),("deactivate","Deactivate",stop.clone()),("stopped","ShipGetInfo",vec![])] {
            plan.exchange(id,peer.account,"dogmaIM",method,super::packet_capture::primitive(&Value::Tuple(args)));
        }
        if let Some(hit)=&penetration { hit.plan(&mut plan,peer.account); }
        let mut capture=Capture::freeze(POLICY,scenario,exact,plan);
        capture.retain_notifications();
        capture.state("before-action",peer.account,contract);
        if let Some(charge)=rig.charge {
            rpc(&mut peer,&mut capture,"load","LoadAmmo",vec![Value::Int(rig.ship.ship),Value::list([Value::Int(module)]),
                Value::list([Value::Int(rig.ship.items[2])]),Value::Int(rig.ship.ship)]).await;
            tokio::time::timeout(WAIT,async {
                loop {
                    if rig.world.with(rig.system,move |s|s.loaded_effective(ship,module)
                        .is_some_and(|v|v.1==charge && v.2>0 && !v.3)).await.unwrap()
                        && !crate::services::tests::module_reloading(module) { break; }
                    assert!(rig.world.after(rig.system,100).await);
                }
            }).await.expect("real script reload completion");
        }
        let before=rpc(&mut peer,&mut capture,"baseline","ShipGetInfo",vec![]).await;
        if !repair { for (&attr,&want) in attrs.iter().zip(&baseline) { close(value(&before,item,attr),want); } }
        let from=peer.notices.len();
        rpc(&mut peer,&mut capture,"activate","Activate",activation).await;
        until(&mut peer,&mut capture,|p| {
            if !effect_seen(p,from,module,effect,1) { return false; }
            let rows=changes(p,from);
            changed_attrs.iter().all(|&attr|rows.iter().any(|r|r[2].as_int()==Some(item) && r[3].as_int()==Some(i64::from(attr))))
                && (!repair || (p.notices[from..].iter().any(|(n,a)|n=="OnDamageStateChange" && a[0].as_int()==Some(item))
                    && (effect!=EFFECT_FUELED_SHIELD_BOOSTING || rows.iter().any(|r|
                        r[3].as_int()==Some(i64::from(ATTR_QUANTITY)) && r[2].items().is_some_and(|key|key.len()==3 && key[0].as_int()==Some(ship))))))
        }).await;
        let active=rpc(&mut peer,&mut capture,"active","ShipGetInfo",vec![]).await;
        if repair {
            let row=changes(&peer,from).into_iter().find(|r|r[2].as_int()==Some(item) && r[3].as_int()==Some(i64::from(ATTR_SHIELD_CHARGE))).expect("shield repair MAC");
            close(row[5].as_float().unwrap()-row[6].as_float().unwrap(),amount);
            assert!(value(&active,item,ATTR_SHIELD_CHARGE)>value(&before,item,ATTR_SHIELD_CHARGE));
        } else {
            for &attr in &changed_attrs {
                let index=attrs.iter().position(|&candidate|candidate==attr).unwrap();
                assert_attributes(&peer,from,item,&[attr],&[expected[index]]);
            }
            for (&attr,&want) in attrs.iter().zip(&expected) { close(value(&active,item,attr),want); }
        }
        let from=peer.notices.len();
        rpc(&mut peer,&mut capture,"deactivate","Deactivate",stop).await;
        until(&mut peer,&mut capture,|p|effect_seen(p,from,module,effect,0) && (repair || {
            let rows=changes(p,from);
            changed_attrs.iter().all(|&attr|rows.iter().any(|r|r[2].as_int()==Some(item) && r[3].as_int()==Some(i64::from(attr))))
        })).await;
        let stopped=rpc(&mut peer,&mut capture,"stopped","ShipGetInfo",vec![]).await;
        if !repair { for (&attr,&want) in attrs.iter().zip(&baseline) { close(value(&stopped,item,attr),want); } }
        if let Some(hit)=&penetration { hit.apply(&rig,&mut peer,&mut capture).await; }
        capture.finish();
        peer.close().await;
    }).await;
    rig.cleanup().await;
    if let Err(panic)=result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated SDE database; one exact per process; native capture SOURCE"]
async fn shield_boosters_emit_real_cache_inputs() {
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=crate::tests::shared_sde(&db).await;
    for (effect,name) in [(EFFECT_SHIELD_BOOSTING,"ordinary"),(EFFECT_FUELED_SHIELD_BOOSTING,"ancillary")] {
        let module=sde.types.iter().filter(|t|t.category_id==Some(infinity_core::consts::CATEGORY_MODULE)
            && t.published==Some(true) && t.effects().iter().any(|e|e.effect_id==effect))
            .min_by_key(|t|t.type_id).expect("published shield booster").type_id;
        scenario(name,"client::tests::shield_active::shield_boosters_emit_real_cache_inputs",module,effect,None).await;
    }
}
#[tokio::test]
#[ignore = "requires dedicated SDE database; one exact per process; native capture SOURCE"]
async fn hardener_emits_real_cache_inputs() {
    scenario("hardener","client::tests::shield_active::hardener_emits_real_cache_inputs",HARDENER,HARDENER_EFFECT,None).await;
}
#[tokio::test]
#[ignore = "requires dedicated SDE database; one exact per process; native capture SOURCE"]
async fn tracking_computer_scripts_emit_real_cache_inputs() {
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=crate::tests::shared_sde(&db).await;
    let range_bonus=attribute(&sde,"maxRangeBonusBonus");
    let tracking_bonus=attribute(&sde,"trackingSpeedBonusBonus");
    let group=sde.types.get(TRACKING_SCRIPT).unwrap().group_id;
    let range=sde.types.iter().find(|t|t.category_id==Some(CATEGORY_CHARGE) && t.published==Some(true) && t.group_id==group
        && t.attribute(range_bonus).unwrap_or(0.0)>0.0 && t.attribute(tracking_bonus).unwrap_or(0.0)<0.0).expect("published optimal-range script").type_id;
    for (name,script) in [("tracking-bare",None),("tracking-script",Some(TRACKING_SCRIPT)),("range-script",Some(range))] {
        scenario(name,"client::tests::shield_active::tracking_computer_scripts_emit_real_cache_inputs",TC,EFFECT_GUNNERY_MAX_RANGE_FALLOFF_TRACKING_SPEED_BONUS,script).await;
    }
}
