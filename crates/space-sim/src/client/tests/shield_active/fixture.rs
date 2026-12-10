//! Cold authored fixture and genuine selected-character TCP connection.
//! Uses the shared ship/skill/condition DAOs before login, never notification
//! injection or a stand-in service dispatcher. No runtime production changes.
use super::*;

pub(super) struct Rig {
    pub db: Db, pub sde: Arc<infinity_sde::Sde>, pub world: Arc<crate::space::World>,
    pub cfg: Arc<Config>, pub system: i64, pub ship: ShipFixture,
    pub charge: Option<i32>,
}
impl Rig {
    pub async fn new(module: i32, effect: i32, script: Option<i32>) -> Self {
        crate::tests::init_config();
        let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde=crate::tests::shared_sde(&db).await;
        let system=sde.map.systems().find(|s|s.constellation_id.is_some() && s.region_id.is_some()
            && sde.map.is_public_system(s.solar_system_id)).unwrap().solar_system_id;
        let duration=sde.dogma.effect(effect).unwrap().duration_attribute_id.unwrap();
        let reload=attribute(&sde,"reloadTime");
        let attrs=[(duration,2000.0),(reload,1000.0)];
        let mut specs=vec![ShipItemSpec { type_id:module,flag_id:FLAG_MED_SLOT_FIRST,quantity:1,singleton:true,online:true,attributes:&attrs },
            ShipItemSpec { type_id:GUN,flag_id:FLAG_HI_SLOT_FIRST,quantity:1,singleton:true,online:true,attributes:&[] }];
        let charge=script.or_else(||(effect==EFFECT_FUELED_SHIELD_BOOSTING).then(|| {
            let module=sde.types.get(module).unwrap();
            // Match service-private charge admission without widening its visibility.
            let groups=["chargeGroup1","chargeGroup2","chargeGroup3","chargeGroup4","chargeGroup5"]
                .map(|name|module.attribute(attribute(&sde,name)));
            let size_attr=attribute(&sde,"chargeSize");
            let module_size=module.attribute(size_attr).filter(|size|*size>0.0);
            let cap=module.capacity.or_else(||module.attribute(attribute(&sde,"capacity"))).expect("module capacity");
            sde.types.iter().filter(|t|t.category_id==Some(CATEGORY_CHARGE) && t.published==Some(true)
                && t.group_id.is_some_and(|group|groups.contains(&Some(f64::from(group))))
                && module_size.is_none_or(|size|t.attribute(size_attr)==Some(size))
                && t.volume.is_some_and(|v|v>0.0 && v<=cap))
                .min_by(|a,b|a.volume.unwrap().total_cmp(&b.volume.unwrap())).expect("ancillary booster charge").type_id
        }));
        if let Some(charge)=charge {
            specs.push(ShipItemSpec { type_id:charge,flag_id:FLAG_CARGO,quantity:1,singleton:false,online:false,attributes:&[] });
        }
        let ship=create_ship(&db,HULL,ShipLocation::Space { system },&specs).await.unwrap();
        let setup=crate::tests::catch_scenario(async {
            let map=sde.map.system(system).unwrap();
            infinity_storage::dao::characters::ship::location(&db,ship.character,system,
                map.constellation_id.unwrap(),map.region_id.unwrap()).await.unwrap();
            infinity_storage::dao::items::ship::position(&db,ship.ship,system,[1e15,0.0,0.0]).await.unwrap();
            for (attr,value) in [(ATTR_CPU_OUTPUT,1e9),(ATTR_POWER_OUTPUT,1e9),(ATTR_CAPACITOR_CAPACITY,1e9),
                (ATTR_RECHARGE_RATE,1e15),(ATTR_SHIELD_CAPACITY,1e6),(ATTR_SHIELD_RECHARGE_RATE,1e30)] {
                dogma::set_override(&db,ship.ship,attr,value).await.unwrap();
            }
            if effect==HARDENER_EFFECT {
                // Explicit source enables the existing fitted low-shield rule.
                dogma::set_override(&db,ship.ship,ATTR_SHIELD_UNIFORMITY,0.75).await.unwrap();
            }
            dogma::save_conditions(&db,system,&[ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE],
                &[(ship.ship,[1000.0,0.0,0.0],infinity_core::time::filetime_now())]).await.unwrap();
            let mut skills=std::collections::BTreeMap::<i32,i32>::new();
            for t in [HULL,GUN,module] {
                for (skill,level) in infinity_social::skills::requirements::requirements(&sde,t) {
                    skills.entry(skill).and_modify(|v|*v=(*v).max(level)).or_insert(level);
                }
            }
            for (skill,level) in skills {
                let rank=sde.types.get(skill).unwrap().attribute(ATTR_SKILL_TIME_CONSTANT).unwrap();
                training::starting_skill(&db,ship.character,skill,level,
                    infinity_social::skills::formulas::sp_for_level(rank,i64::from(level))).await.unwrap();
            }
            if effect==HARDENER_EFFECT {
                // A binary-exact low shield fraction keeps passive recharge
                // roundoff out of the independent damage-plan receipt.
                let fit=crate::services::fit::Fit::load(&db,sde.clone(),ship.character,ship.ship).await.unwrap();
                dogma::set_override(&db,ship.ship,ATTR_SHIELD_CHARGE,
                    fit.dogma.value(Key::Ship,ATTR_SHIELD_CAPACITY)/1024.0).await.unwrap();
            }
        }).await;
        if let Err(panic)=setup {
            cleanup_ship(&db,None,ship).await.unwrap();
            std::panic::resume_unwind(panic);
        }
        let world=crate::space::World::new(db.clone(),sde.clone(),0);
        Self { db,sde,world,cfg:Arc::new(Config::default()),system,ship,charge }
    }
    pub async fn login(&self) -> Peer {
        let mut peer=Peer::connect(&self.db,&self.sde,&self.world,&self.cfg,&self.ship,1).await;
        peer.request("charUnboundMgr","SelectCharacterID",vec![Value::Int(self.ship.character)],1,None).await;
        peer.request("beyonce","CmdStop",vec![],2,None).await;
        assert!(self.world.after(self.system,1100).await);
        peer.request("beyonce","MachoBindObject",vec![Value::Int(self.system),Value::None],3,None).await;
        peer
    }
    pub async fn cleanup(self) {
        let mut barrier=crate::live_sessions::register(self.ship.account,true).unwrap();
        tokio::time::timeout(WAIT,barrier.wait_for_predecessor()).await.expect("session cleanup");
        drop(barrier);
        cleanup_ship(&self.db,Some(&self.world),self.ship).await.unwrap();
    }
}
