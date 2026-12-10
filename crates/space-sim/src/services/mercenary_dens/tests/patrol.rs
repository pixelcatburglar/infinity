//! Seneschal's once-per-lifetime real combat-response NPCs.
//! Uses accepted hostile combat facts, actual NPC effects and ordinary death;
//! no NPC factory, force-loss or synthetic squad state is installed by tests.
use super::{Fixture,service,session};
use crate::services::combat::damage::{self,DamageSource};
use infinity_storage::dao::mercenary_dens;
use std::sync::Arc;

async fn hit(f:&Fixture,system:i64,target:i64,attacker:i64,ship:i64,raw:f64) {
    let weak=Arc::downgrade(&f.resources.world);
    let (attempt,kind)=f.resources.world.with(system,move |s| {
        let facts=s.prepare_combat_source(ship,None,None,None,infinity_service::facts::FactOrigin::Natural,
            crate::space::targeting::next_generation(),1,1,move |s|s.pilot_ball(attacker).is_some_and(|b|b.id==ship)).unwrap();
        (crate::services::effects::space_source::PreparedCombatAttempt::new(facts,weak,system),s.ball(ship).unwrap().type_id)
    }).await.unwrap();
    let source=DamageSource {attacker_id:Some(attacker),source_ship_id:Some(ship),source_ship_type:Some(kind),facts:Some(attempt.facts()),..Default::default()};
    let outcome=damage::apply_damage_guarded(&f.resources.db,&f.resources.world,system,target,[raw,0.0,0.0,0.0],source,false,|_|true).await.unwrap().unwrap();
    assert!(outcome.dealt>0.0);drop(attempt);
}
pub(super) async fn run(f:&Fixture,c:&mut crate::client::Client,item:i64,ordinary:i64) {
    let row=mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap();
    let policy=service::production::current().unwrap();let patrol=policy.patrols.iter().find(|r|r.den_type==row.type_id).unwrap();
    let (system,attacker,ship)=(row.system_id,f.ids.characters[2],f.ids.ships[2]);
    let position=f.resources.world.ball(system,item).await.unwrap();
    session::place(f,c,system,[position.pos[0]+f64::from(position.radius)+5000.0,position.pos[1],position.pos[2]]).await;
    let roster:Arc<[i32]>=patrol.ships.iter().map(|r|r.type_id).collect();
    let types=roster.clone();
    assert!(f.resources.world.with(system,move |s|!s.balls().any(|b|types.contains(&b.type_id)&&s.is_npc(b.id))).await.unwrap());
    hit(f,system,item,attacker,ship,1.0).await;
    let guards=tokio::time::timeout(std::time::Duration::from_secs(30),async {
        loop {
            let types=roster.clone();
            let guards=f.resources.world.with(system,move |s|s.balls().filter(|b|types.contains(&b.type_id)&&s.is_npc(b.id)).map(|b|b.id).collect::<Vec<_>>()).await.unwrap();
            if guards.len()==2 {break guards;}
            assert!(f.resources.world.after(system,100).await);
        }
    }).await.expect("accepted hostile hit creates the authored real response group");
    let mut expected:Vec<_>=patrol.ships.iter().flat_map(|r|std::iter::repeat_n(r.type_id,r.count as usize)).collect();expected.sort_unstable();
    let corporation=patrol.corporation;
    let ids=guards.clone();let mut actual=f.resources.world.with(system,move |s|ids.iter().map(|id| {
        assert!(s.is_npc(*id));let ball=s.ball(*id).unwrap();assert_eq!(ball.corp_id,corporation);ball.type_id
    }).collect::<Vec<_>>()).await.unwrap();actual.sort_unstable();assert_eq!(actual,expected);
    let old=f.resources.world.with(system,move |s|s.combat_health_scalars(ship).unwrap()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(120),async {
        loop {
            let current=f.resources.world.with(system,move |s|s.combat_health_scalars(ship).unwrap()).await.unwrap();
            if current.1[0]<old.1[0]||current.1[1]>old.1[1]||current.1[2]>old.1[2] {break;}
            assert!(f.resources.world.after(system,100).await);
        }
    }).await.expect("real response NPC cycles must damage the actual hostile attacker");
    assert_eq!(mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap().owner_id,f.ids.characters[0]);
    for guard in &guards {
        let id=*guard;
        let raw=f.resources.world.with(system,move |s| {
            let (max,_)=s.combat_health_scalars(id).unwrap();
            let resonance=s.resident_fit(id,|fit,_|[infinity_core::consts::dogma::ATTR_SHIELD_EM_DAMAGE_RESONANCE,
                infinity_core::consts::dogma::ATTR_ARMOR_EM_DAMAGE_RESONANCE,infinity_core::consts::dogma::ATTR_STRUCTURE_EM_DAMAGE_RESONANCE]
                .into_iter().map(|a|fit.dogma.value(infinity_dogma::Key::Ship,a)).fold(f64::INFINITY,f64::min)).unwrap();
            max.iter().sum::<f64>()/resonance*10.0
        }).await.unwrap();
        hit(f,system,id,attacker,ship,raw).await;
        assert!(f.resources.world.ball(system,id).await.is_none());
    }
    assert!(mercenary_dens::get(&f.resources.db,item).await.unwrap().unwrap().patrol_triggered);
    hit(f,system,item,attacker,ship,1.0).await;
    assert!(f.resources.world.after(system,500).await);
    let ids=guards;
    let types=roster.clone();
    assert!(f.resources.world.with(system,move |s|ids.iter().all(|id|!s.contains(*id))
        &&!s.balls().any(|b|types.contains(&b.type_id)&&s.is_npc(b.id))).await.unwrap(),"later accepted damage cannot replace a cleared lifetime response");
    let standard=mercenary_dens::get(&f.resources.db,ordinary).await.unwrap().unwrap();
    assert!(!standard.patrol_triggered);
    assert!(f.resources.world.with(standard.system_id,move |s|!s.balls().any(|b|roster.contains(&b.type_id)&&s.is_npc(b.id))).await.unwrap());
    c.leave_world().await.expect("the actual hostile pilot settles before the response scene ends");
}
