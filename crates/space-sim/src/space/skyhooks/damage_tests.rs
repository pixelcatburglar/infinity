//! Pure actor/kernel regression; no database, wall-clock override or 36h wait.
//! The integration player flow separately covers real silo damage and pickup.
//! Deadline publications below are legal committed-state inputs to the actor;
//! this does not claim a durable death transaction or elapsed reinforcement.
use super::*;
use crate::{services::{fit::Fit,combat::{damage::DamageSource,groups_health::ShipStats}},space::combat::ActorDamageOutcome};
use infinity_storage::dao::skyhooks::SkyhookRow;
use infinity_core::time::filetime_now;

fn condition() -> Condition {
    Condition {now:[100.0;3],stats:ShipStats{max:[100.0;3],resonance:[[1.0;4];3],shield_tau_ms:1e30,shield_uniformity:1.0},shield_at:filetime_now()}
}
fn budget(limits:[f64;3])->Budget {
    Budget{limits,slots:[[0.0;3];DAMAGE_WINDOW],seconds:[0;DAMAGE_WINDOW],last_hit:0}
}
fn scene()->System {
    crate::tests::init_config();
    let sde=infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES,crate::tests::SUPER_WEAPON_CONTENT));
    let mut s=System::default();
    for (item,pilot) in [(8,None),(3,Some(3))] {
        s.add_persistent_ship(crate::space::fighters::tests::ball(item,pilot));
        s.install_condition(item,condition(),Fit::for_space_type(sde.clone(),1,Vec::new()));
    }
    s.update_skyhook(SkyhookRow{item_id:8,silo_id:None,system_id:1,planet_id:2,corporation_id:1,alliance_id:None,take_acl:None,
        active:true,state:"shield_vulnerable".into(),revision:0,content_version:"actor-fixture".into(),definitions_version:"actor-fixture".into(),
        settled_at:0,deployed_at:0,activation_at:None,reinforced_until:None,repair_at:None,window_start:None,window_end:None,window_generation:0,
        window_announced:false,window_open:false,link_character:None,link_ship:None,link_started:None,link_complete:None,link_alerts:0,
        shield:1.0,armor:1.0,hull:1.0,silo_shield:1.0,x:0.0,y:0.0,z:0.0});
    s.skyhooks.damage.insert(8,budget([5.0,10.0,10.0]));
    s
}
fn hit(s:&mut System,raw:f64)->Option<ActorDamageOutcome> {
    let facts=s.prepare_combat_source(3,None,None,None,infinity_service::facts::FactOrigin::Natural,
        crate::space::targeting::next_generation(),1,1,|_|true).unwrap();
    let source=DamageSource{facts:Some(facts),source_ship_id:Some(3),..Default::default()};
    let outcome=s.apply_damage(8,[raw,0.0,0.0,0.0],source,false).unwrap()?;
    if outcome.dealt>0.0&&!outcome.lethal {
        s.skyhook_hit(8,outcome.old,outcome.new,s.combat_observed_time(),&outcome.source);
    }
    Some(outcome)
}
fn release_reinforcement(s:&mut System) {
    let mut row=s.skyhook_row(8).unwrap().clone();
    assert_eq!(row.state,"armor_reinforce");
    row.revision+=1;row.state="armor_vulnerable".into();row.reinforced_until=None;
    row.shield=0.0;row.repair_at=Some(filetime_now()+crate::services::skyhooks::deadlines::REPAIR_SECONDS*FILETIME_SECOND);
    s.update_skyhook(row);
}

#[test]
fn body_cap_reinforcement_repair_and_first_lethal_actor_flow() {
    let mut s=scene();
    // A typed oversized hit is absorbed normally, then capped before facts/HP.
    s.skyhooks.damage.insert(8,budget([2.0,10.0,10.0]));
    let first=hit(&mut s,1000.0).unwrap();
    assert_eq!((first.dealt,first.new),(40.0,[60.0,100.0,100.0]));
    assert_eq!(hit(&mut s,1000.0).unwrap().dealt,0.0);
    let b=&s.skyhooks.damage[&8];
    assert_eq!(b.available(b.last_hit+19*FILETIME_SECOND,0),0.0);
    assert_eq!(b.available(b.last_hit+20*FILETIME_SECOND,0),40.0,"kernel window expires without changing any clock");

    let mut s=scene();
    let shield=hit(&mut s,1000.0).unwrap();
    assert_eq!(shield.new,[0.0,100.0,100.0]);assert!(!shield.lethal);
    assert!(s.skyhook_damage_immune(8));assert!(hit(&mut s,1000.0).is_none());
    release_reinforcement(&mut s);
    assert!(!s.skyhook_damage_immune(8));assert!(s.skyhook_shield_frozen(8));
    let armor=hit(&mut s,150.0).unwrap();
    assert_eq!(armor.new,[0.0,0.0,50.0]);assert!(!armor.lethal);
    assert_eq!(s.skyhook_row(8).unwrap().state,"hull_vulnerable");
    let mut repaired=s.skyhook_row(8).unwrap().clone();
    repaired.revision+=1;repaired.state="shield_vulnerable".into();repaired.repair_at=None;
    repaired.shield=1.0;repaired.armor=1.0;repaired.hull=1.0;
    s.update_skyhook(repaired);
    assert_eq!(s.actor_combat[&8].health.single().unwrap().now,[100.0;3],"repair restores actual remaining HP in all three layers");
    assert_eq!(s.combat_health_scalars(8).unwrap().1,[100.0,0.0,0.0],"shared readout is shield remaining, armor damage, hull damage");
    assert!(!s.skyhook_shield_frozen(8));assert_eq!(s.ball(8).unwrap().health,[1.0;3]);

    // A separate legal body lifetime reaches the actual shared first-lethal
    // transition; publication/finalization is checked, not a fabricated DB kill.
    let mut s=scene();
    hit(&mut s,1000.0).unwrap();release_reinforcement(&mut s);
    hit(&mut s,150.0).unwrap();
    let death=hit(&mut s,50.0).unwrap();assert!(death.lethal);
    let snapshot=death.first_lethal.unwrap();assert_eq!(snapshot.item_id,8);
    assert!(hit(&mut s,1.0).is_none(),"dying lifetime cannot be killed twice");
    assert!(!s.finalize_dying(8,snapshot.token.wrapping_add(1),snapshot.generation));
    s.remove_skyhook(8);
    assert!(s.finalize_dying(8,snapshot.token,snapshot.generation));
    assert!(s.ball(8).is_none());assert!(s.skyhook_row(8).is_none());
    assert!(!s.actor_combat.contains_key(&8));
}
