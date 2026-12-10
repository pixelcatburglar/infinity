//! One controlled fitted low-shield hit in the existing hardener TCP scenario.
//! Expectations use pre-action inactive fit operands, never planner output.
//! The test-only sample bridge submits a real plan through ordinary combat
//! reservation/commit; the production completion publishes all wire notices.
use super::*;

const RAW: [f64; 4] = [8.0; 4];
const SAMPLE: f64 = 0.0;
const ARMOR: [i32; 4] = [ATTR_ARMOR_EM_DAMAGE_RESONANCE, ATTR_ARMOR_THERMAL_DAMAGE_RESONANCE,
    ATTR_ARMOR_KINETIC_DAMAGE_RESONANCE, ATTR_ARMOR_EXPLOSIVE_DAMAGE_RESONANCE];
const HEALTH: [i32; 3] = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE];

pub(super) struct Penetration {
    pub oracle: Json,
    layers: [f64; 3], armor: [f64; 4], after: [f64; 3],
}
impl Penetration {
    pub fn freeze(fit: &crate::services::fit::Fit) -> Self {
        let max=[ATTR_SHIELD_CAPACITY,ATTR_ARMOR_HP,ATTR_STRUCTURE_HP].map(|a|fit.dogma.value(Key::Ship,a));
        let before=[fit.dogma.value(Key::Ship,ATTR_SHIELD_CHARGE),max[1],max[2]];
        let uniformity=fit.dogma.value(Key::Ship,ATTR_SHIELD_UNIFORMITY);
        let resonance=ARMOR.map(|a|fit.dogma.value(Key::Ship,a));
        let armor=std::array::from_fn(|i|RAW[i]*resonance[i]);
        let loss=armor.iter().sum::<f64>();
        assert!(before[0]>0.0 && before[0]/max[0]<1.0-uniformity && uniformity<1.0);
        assert!(loss>0.0 && loss<max[1],"controlled hit must not overflow armor");
        let layers=[0.0,loss,0.0];
        let after=[before[0],max[1]-loss,max[2]];
        let oracle=json!({"absorption":"fitted","force_loss":false,"raw":RAW,"sample":SAMPLE,
            "uniformity":uniformity,"max":max,"before":before,"armor_resonance":resonance,
            "layers":layers,"armor":armor,"after":after,
            "fractions":[after[0]/max[0],after[1]/max[1],after[2]/max[2]],
            "health_attributes":HEALTH,"health_values":[after[0],loss,0.0]});
        Self { oracle,layers,armor,after }
    }
    fn action(&self) -> Json { json!({"absorption":"fitted","raw":RAW,"sample":SAMPLE,"force_loss":false}) }
    fn result(&self) -> Json { json!({"layers":self.layers,"armor":self.armor,"after":self.after}) }
    pub fn plan(&self, plan: &mut Plan, account: i64) {
        plan.state("damage-action",account,self.action());
        plan.state("damage-result",account,self.result());
        plan.exchange("damaged",account,"dogmaIM","ShipGetInfo",json!([]));
    }
    pub async fn apply(&self, rig: &Rig, peer: &mut Peer, capture: &mut Capture) {
        capture.state("damage-action",peer.account,self.action());
        let from=peer.notices.len();
        let (db,system,ship)= (rig.db.clone(),rig.system,rig.ship.ship);
        let (layers,armor,after)=(self.layers,self.armor,self.after);
        let (actual_layers,actual_armor,actual_after)=rig.world.with(system,move |s| {
            let facts=s.prepare_combat_source(ship,None,None,None,infinity_service::facts::FactOrigin::Natural,
                crate::space::targeting::next_generation(),1,1,|_|true).expect("controlled real combat source");
            let source=crate::services::combat::damage::DamageSource { facts:Some(facts),source_ship_id:Some(ship),..Default::default() };
            let at=s.combat_observed_time();
            let (frozen,planned_layers,planned_armor,planned_after)=crate::space::combat::tests::capture::plan_sampled_damage(
                s,ship,RAW,source,at,SAMPLE).expect("controlled fitted damage plan");
            for i in 0..3 { close(planned_layers[i],layers[i]); close(planned_after[i],after[i]); }
            for i in 0..4 { close(planned_armor[i],armor[i]); }
            let outcome=frozen.commit(s).expect("real damage reservation").expect("real committed hit");
            assert!(!outcome.lethal);
            let actual=outcome.new;
            let (completed,loss)=crate::services::combat::damage::complete_damage_outcome(s,&db,system,ship,outcome)
                .expect("production damage completion");
            assert!(!completed.lethal && loss.is_none());
            (planned_layers,planned_armor,actual)
        }).await.expect("controlled damage actor");
        until(peer,capture,|p|p.notices[from..].iter().any(|(name,args)|name=="OnDamageStateChange"
            && args[0].as_int()==Some(ship)) && changes(p,from).iter().any(|row|row[2].as_int()==Some(ship)
                && row[3].as_int()==Some(i64::from(ATTR_ARMOR_DAMAGE)))).await;
        let notice=peer.notices[from..].iter().find(|(name,args)|name=="OnDamageStateChange"
            && args[0].as_int()==Some(ship)).unwrap().1[1].items().unwrap();
        let fractions=self.oracle["fractions"].as_array().unwrap();
        close(notice[0].items().unwrap()[0].as_float().unwrap(),fractions[0].as_f64().unwrap());
        for i in 1..3 { close(notice[i].as_float().unwrap(),fractions[i].as_f64().unwrap()); }
        assert_attributes(peer,from,ship,&[ATTR_ARMOR_DAMAGE],&[self.layers[1]]);
        capture.state("damage-result",peer.account,json!({"layers":actual_layers,"armor":actual_armor,"after":actual_after}));
        let info=rpc(peer,capture,"damaged","ShipGetInfo",vec![]).await;
        for (i,&attr) in HEALTH.iter().enumerate() {
            close(value(&info,ship,attr),self.oracle["health_values"][i].as_f64().unwrap());
        }
    }
}
