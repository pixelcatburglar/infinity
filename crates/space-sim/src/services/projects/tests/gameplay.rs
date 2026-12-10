//! Natural gameplay drivers for corporation project consumers.
//! Uses the same piloted-hull admission, custody-bound mining delivery and combat
//! actor APIs as gameplay. Static inputs come from SDE; persistent source facts
//! are never inserted or synthesized by these fixtures.
use std::sync::Arc;
use infinity_core::consts::{CATEGORY_ASTEROID, CATEGORY_SHIP, FLAG_CARGO};
use crate::{db::{Db, outbox::Outbox}, services::{fit::Fit, mining, inventory::hold_storage}, space::World};
use super::fixture::Scene;

#[derive(Clone,Copy)]
pub(super) struct Hull {
    pub ship: i64,
    pub kind: i32,
    pub actor: i64,
    pub system: i64,
}
impl Hull {
    pub(super) async fn new(scene: &Scene, index: usize) -> Self {
        Self::of_type(scene,index,Self::cargo_type(scene.gateway.world.sde())).await
    }
    pub(super) fn cargo_type(sde:&infinity_sde::Sde)->i32 {
        sde.types.iter().filter(|t| t.published == Some(true)
            && t.category_id == Some(CATEGORY_SHIP)
            && t.capacity.is_some_and(|v| v >= 1000.0)
            && [infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY,
                infinity_core::consts::dogma::ATTR_ARMOR_HP,
                infinity_core::consts::dogma::ATTR_STRUCTURE_HP].iter()
                .all(|a| t.attribute(*a).is_some_and(|v| v >= 1000.0)))
            .min_by_key(|t| t.type_id).expect("published cargo hull with all three health layers").type_id
    }
    pub(super) async fn of_type(scene: &Scene, index: usize, kind: i32) -> Self {
        let hull = Self::allocate(scene,index,kind).await;
        hull.admit(scene).await;
        hull
    }
    pub(super) async fn allocate(scene: &Scene, index: usize, kind: i32) -> Self {
        let actor = scene.actor(index);
        let system = scene.pilots[0].client.session.int("solarsystemid2").unwrap();
        let position=[crate::services::tests::fixture::space_arena_x(scene.gateway.world.sde(),system),0.0,0.0];
        let ship = infinity_storage::dao::items::creation::positioned(&scene.db,kind,actor,system,position).await.unwrap();
        infinity_storage::dao::items::ship_assembly::begin_new(&scene.db,&[ship]).await.unwrap();
        // A real fitted recharge attribute makes these short fixture actions
        // effectively non-recharging; the actor clock itself is unchanged.
        infinity_storage::dao::items::dogma::set_override(&scene.db,ship,
            infinity_core::consts::dogma::ATTR_SHIELD_RECHARGE_RATE,1.0e300).await.unwrap();
        Self { ship,kind,actor,system }
    }
    pub(super) async fn admit(&self, scene: &Scene) {
        let (ship,kind,actor,system) = (self.ship,self.kind,self.actor,self.system);
        scene.db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2,home_station_id=$3 WHERE character_id=$1",
            &[&actor,&system,&scene.station]).await.unwrap();
        infinity_storage::dao::characters::selection::set_ship(&scene.db,actor,ship).await.unwrap();
        let corporation_id = scene.pilots.iter().find(|p|p.ids.character==actor).unwrap().client.session.int("corpid").unwrap();
        let shape=infinity_storage::dao::items::repairable_ship::capture_many(&scene.db,
            &[infinity_storage::dao::repairable_ship::ItemId::new(ship).unwrap()]).await.unwrap().pop().unwrap();
        let position=[shape.x.unwrap(),shape.y.unwrap(),shape.z.unwrap()];
        let row = infinity_storage::dao::items::space_ships::FreeShip {
            item_id:ship,type_id:kind,owner_id:actor,corporation_id,alliance_id:-1,pos:position,
        };
        let prepared = crate::services::ship::balls::piloted(&scene.db,scene.gateway.world.sde().clone(),&row,actor,0.0).await.unwrap();
        scene.gateway.world.system(system).await.unwrap();
        scene.gateway.world.with(system,move |s| {
            if let Some(previous)=s.pilot_ball(actor).map(|b|b.id) { s.remove_ball(previous); }
            prepared.install(s,|s,b|s.add_ship(b));
        }).await.unwrap();
        crate::services::tests::fixture::bind_cold(&scene.gateway.world,system,kind,&[(actor,ship)]).await;
    }
}

/// Physical mining accepted by the canonical custody/hold transaction. The race
/// consumer deliberately leaves the ledger pending until terminal preparation.
pub(super) struct Mining {
    db: Db,
    world: Arc<World>,
    pub hull: Hull,
    pub ore: i32,
    volume: f64,
    rock: i64,
}
impl Mining {
    pub(super) async fn new(scene: &Scene, index: usize) -> Self {
        let mining=Self::allocate(scene,index).await;
        mining.hull.admit(scene).await;
        mining
    }
    pub(super) async fn allocate(scene:&Scene,index:usize)->Self {
        let hull = Hull::allocate(scene,index,Hull::cargo_type(scene.gateway.world.sde())).await;
        let (ore,volume) = scene.gateway.world.sde().types.iter()
            .filter(|t| t.category_id == Some(CATEGORY_ASTEROID)
                && t.group_id.is_some_and(|group| ![infinity_core::consts::GROUP_ICE,
                    infinity_core::consts::GROUP_ANCIENT_COMPRESSED_ICE,
                    infinity_core::consts::GROUP_HARVESTABLE_CLOUD,
                    infinity_core::consts::GROUP_COMPRESSED_GAS,
                    infinity_core::consts::GROUP_TEMPORAL_RESOURCES].contains(&group)))
            .filter_map(|t| t.volume.filter(|v| v.is_finite() && *v > 0.0 && *v <= 1.0).map(|v| (t.type_id,v)))
            .min_by_key(|(kind,_)| *kind).expect("ordinary ore with positive small unit volume");
        let position=[crate::services::tests::fixture::space_arena_x(scene.gateway.world.sde(),hull.system),0.0,0.0];
        let rock = infinity_storage::dao::asteroids::insert_batch(&scene.db,hull.system,
            &[infinity_storage::dao::asteroids::NewAsteroid { field:hull.system,type_id:ore,quantity:1000,radius:1.0,pos:position }])
            .await.unwrap()[0].id;
        Self { db:scene.db.clone(),world:scene.gateway.world.clone(),hull,ore,volume,rock }
    }
    /// Returns the real accepted ledger row, including authoritative occurrence
    /// time. Callers author expected quantity independently before this call.
    pub(super) async fn commit(&self, units: u64) -> crate::dao::mining_ledger::Log {
        let owner = self.hull.actor;
        let ship = self.hull.ship;
        let system = self.hull.system;
        let fit = Fit::load(&self.db,self.world.sde().clone(),owner,ship).await.unwrap();
        let capacity = hold_storage::HoldCapacity::capture(&fit,FLAG_CARGO).unwrap();
        let pending = crate::services::tests::fixture::mining::mining_intent(self.rock,self.ore,self.volume,units as f64);
        let before = crate::dao::mining_ledger::list(&self.db,owner,i64::MIN,i64::MAX).await.unwrap().len();
        let _market = infinity_economy::market::lock().await;
        let result = self.db.transaction(|tx,outbox: &mut Outbox| {
            let pending = pending.clone();
            let sde = self.world.sde().clone();
            Box::pin(async move {
                let bound = hold_storage::bind_hull(tx,&sde,owner,&capacity).await?.expect("live owned mining hull");
                assert_eq!(bound.item.location_id,system);
                let room = hold_storage::bound_room(tx,&sde,&capacity,&bound).await?;
                mining::deliver(tx,outbox,&sde,owner,system,ship,&pending,capacity,system,room,pending.type_id).await
            })
        }, |result,outbox| async move {
            crate::db::outbox::dispatch_sender(result,outbox,&self.world,None)
        }).await.unwrap();
        assert!(matches!(result,mining::DeliveryOutcome::Delivered(_)));
        let mut rows = crate::dao::mining_ledger::list(&self.db,owner,i64::MIN,i64::MAX).await.unwrap();
        assert_eq!(rows.len(),before+1);
        let row = rows.remove(0);
        assert_eq!((row.quantity,row.quantity_wasted,row.type_id),(i64::try_from(units).unwrap(),0,self.ore));
        row
    }
    pub(super) async fn cleanup(&self) {
        self.world.remove_ball(self.hull.system,self.rock).await;
        self.world.remove_ball(self.hull.system,self.hull.ship).await;
        crate::services::combat::forget_ship(self.hull.ship);
        self.world.flush_positions().await.unwrap();
        self.db.execute("DELETE FROM game.asteroids WHERE asteroid_id=$1 AND system_id=$2",
            &[&self.rock,&self.hull.system]).await.unwrap();
    }
}

pub(super) struct Combat {
    db: Db,
    world: Arc<World>,
    pub source: Hull,
    generation: u64,
    sequence: u64,
    pub modules: [i64;5],
    effects: [i64;5],
    types: [i32;5],
}
impl Combat {
    pub(super) async fn new(scene: &Scene, source: Hull) -> Self {
        use crate::services::effects::{EffectKind,registry};
        let mut modules=[0;5];let mut effects=[0;5];let mut types=[0;5];
        for slot in 0..5 {
            let (kind,effect)=scene.gateway.world.sde().types.iter().filter(|t|t.published==Some(true)
                && t.category_id==Some(infinity_core::consts::CATEGORY_MODULE))
                .find_map(|t|t.effects().iter().filter_map(|effect|registry::resolve(scene.gateway.world.sde(),effect.effect_id))
                    .find(|effect|match (slot,effect.kind) {(0|4,EffectKind::Turret)=>true,
                        (1,EffectKind::RemoteRepair {layer:0})=>true,(2|3,EffectKind::RemoteRepair {layer:1})=>true,_=>false})
                    .map(|effect|(t.type_id,effect))).expect("published real damage/remote module");
            modules[slot]=infinity_storage::dao::items::creation::rookie_ship(&scene.db,kind,source.actor,source.ship,
                infinity_core::consts::FLAG_HI_SLOT_FIRST+i32::try_from(slot+1).unwrap()).await.unwrap();
            scene.db.execute("UPDATE game.items SET online=true WHERE item_id=$1",&[&modules[slot]]).await.unwrap();
            types[slot]=kind;effects[slot]=i64::from(effect.id);
        }
        Self { db:scene.db.clone(),world:scene.gateway.world.clone(),source,modules,effects,types,
            generation:crate::space::targeting::next_generation(),sequence:0 }
    }
    async fn attempt(&mut self, slot:usize) -> crate::space::combat_facts::CombatSource {
        self.sequence += 1;
        let (ship,actor,generation,sequence) = (self.source.ship,self.source.actor,self.generation,self.sequence);
        let (module,effect,kind)=(self.modules[slot],self.effects[slot],self.types[slot]);
        self.world.with(self.source.system, move |s| {
            s.prepare_combat_source(ship,Some(module),Some(effect),Some(kind),infinity_service::facts::FactOrigin::Natural,
                generation,sequence,1,move |s| s.pilot_ball(actor).is_some_and(|b| b.id==ship)).unwrap()
        }).await.unwrap()
    }
    pub(super) async fn damage(&mut self, target: i64, amount: f64) -> bool {
        self.damage_slot(target,amount,0).await
    }
    pub(super) async fn fractional_repair(&mut self,target:i64,amount:f64,final_member:bool) {
        let facts=self.attempt(if final_member{3}else{2}).await;
        assert!(matches!(self.world.with(self.source.system,move|s|
            s.repair_condition(target,1,amount,crate::space::combat::RepairSource::Remote(facts))).await.unwrap().unwrap(),
            crate::space::combat::RepairOutcome::Accepted{changed:true}));
    }
    pub(super) async fn setup_damage(&mut self,target:i64,amount:f64)->bool {
        self.damage_slot(target,amount,4).await
    }
    async fn damage_slot(&mut self,target:i64,amount:f64,slot:usize)->bool {
        let facts = self.attempt(slot).await;
        let source = crate::services::combat::damage::DamageSource {
            attacker_id:Some(self.source.actor),source_ship_id:Some(self.source.ship),
            source_ship_type:Some(self.source.kind),facts:Some(facts),..Default::default()
        };
        let db = self.db.clone();
        let system = self.source.system;
        let result = self.world.with(system,move |s|
            crate::services::combat::damage::apply_flat_damage_in_actor(s,&db,system,target,amount,source))
            .await.unwrap().unwrap().expect("accepted real flat damage");
        if let Some(settlement) = result.1 { settlement.await.unwrap().unwrap(); }
        result.0.lethal
    }
    pub(super) async fn capped_pair(&mut self,target:i64,amounts:[f64;2]) {
        let (ship,actor,kind,system,generation,start)=(self.source.ship,self.source.actor,self.source.kind,
            self.source.system,self.generation,self.sequence);
        self.sequence+=6;
        let (modules,effects,types)=(self.modules,self.effects,self.types);
        let db=self.db.clone();
        self.world.with(system,move|s|{
            let mut sequence=start;
            for slot in 0..3 {
                for amount in amounts {
                    sequence+=1;
                    let facts=s.prepare_combat_source(ship,Some(modules[slot]),Some(effects[slot]),Some(types[slot]),
                        infinity_service::facts::FactOrigin::Natural,generation,sequence,1,
                        move|s|s.pilot_ball(actor).is_some_and(|b|b.id==ship)).unwrap();
                    if slot==0 {
                        let source=crate::services::combat::damage::DamageSource{attacker_id:Some(actor),
                            source_ship_id:Some(ship),source_ship_type:Some(kind),facts:Some(facts),..Default::default()};
                        let (outcome,settlement)=crate::services::combat::damage::apply_flat_damage_in_actor(s,&db,system,target,amount,source).unwrap().unwrap();
                        assert!(!outcome.lethal&&settlement.is_none());
                    }else{
                        assert!(matches!(s.repair_condition(target,slot-1,amount,crate::space::combat::RepairSource::Remote(facts)).unwrap(),
                            crate::space::combat::RepairOutcome::Accepted{changed:true}));
                    }
                }
            }
        }).await.unwrap();
    }
}

/// Successful installation only: there is deliberately no CompleteJob call.
pub(super) struct Manufacture {
    pub blueprint: i64,
    pub product: i32,
    pub units: u64,
    station: i64,
    system: i64,
    location: marshal::Value,
}
impl Manufacture {
    pub(super) async fn prepare(scene: &mut Scene, index: usize) -> Self {
        use infinity_sde::industry::MANUFACTURING;
        use infinity_storage::dao::items::{creation,transfers};
        use infinity_core::consts::{FLAG_HANGAR,TYPE_CAPSULE};
        let sde = scene.gateway.world.sde().clone();
        let station = sde.map.station(scene.station).unwrap();
        assert!(infinity_economy::industry::Facility::from_station(&sde,station).unwrap()
            .activities().contains(&MANUFACTURING),"the preselected initial station must retain manufacturing admission");
        let system = station.solar_system_id.unwrap();
        let station = station.station_id;
        let blueprint_type = sde.types.iter().filter(|t| t.published==Some(true) && sde.is_tradable(t.type_id))
            .filter_map(|t| sde.industry.activity(t.type_id,MANUFACTURING).map(|a|(t.type_id,a)))
            .filter(|(_,a)| a.products.len()==1 && a.products[0].1>0 && a.time>0.0
                && a.materials.iter().all(|(_,quantity)| *quantity>0 && *quantity<1000))
            .min_by_key(|(kind,_)| *kind).expect("small published manufacturing blueprint").0;
        let activity = sde.industry.activity(blueprint_type,MANUFACTURING).unwrap();
        let actor = scene.actor(index);
        for &(skill,level) in &activity.skills {
            let rank = infinity_social::skills::training::skill_type(&sde,skill).rank;
            infinity_storage::dao::skills::training::set_level(&scene.db,actor,skill,level,
                infinity_social::skills::formulas::sp_for_level(rank,i64::from(level))).await.unwrap();
        }
        let ship = creation::rookie_ship(&scene.db,TYPE_CAPSULE,actor,station,FLAG_HANGAR).await.unwrap();
        infinity_storage::dao::characters::selection::set_ship(&scene.db,actor,ship).await.unwrap();
        let blueprint = creation::rookie_ship(&scene.db,blueprint_type,actor,station,FLAG_HANGAR).await.unwrap();
        for &(kind,quantity) in &activity.materials {
            transfers::insert(&scene.db,kind,actor,station,FLAG_HANGAR,quantity+10).await.unwrap();
        }
        let client = &mut scene.pilots[index].client;
        client.session.apply(vec![("stationid",marshal::Value::Int(station)),("solarsystemid2",marshal::Value::Int(system)),
            ("solarsystemid",marshal::Value::None),("shipid",marshal::Value::Int(ship))]);
        let facility = infinity_economy::industry::Facility::from_station(&sde,sde.map.station(station).unwrap()).unwrap();
        let location = infinity_economy::industry::authorization::locations(&scene.db,&sde,actor,actor,&facility)
            .await.unwrap().remove(0).value();
        Self { blueprint,product:activity.products[0].0,units:u64::try_from(activity.products[0].1).unwrap(),
            station,system,location }
    }
    pub(super) async fn install(&self, scene: &mut Scene, index: usize) -> i64 {
        use marshal::Value as M;
        let request = M::dict([("blueprintID",M::Int(self.blueprint)),("facilityID",M::Int(self.station)),
            ("activityID",M::Int(i64::from(infinity_sde::industry::MANUFACTURING))),("runs",M::Int(1)),
            ("licensedRuns",M::Int(1)),("inputLocation",self.location.clone()),("outputLocation",self.location.clone()),
            ("account",M::tuple([M::Int(scene.actor(index)),M::Int(i64::from(infinity_core::consts::ACCOUNT_CASH))]))]);
        let args = [request];
        let kwargs = M::Dict(vec![]);
        let call = infinity_service::call::Call { request:None,service:"industryManager",method:"InstallJob",
            args:&args,kwargs:&kwargs,bound:false,bind_params:None };
        let id = crate::services::dispatch(&mut scene.pilots[index].client,&call).await.unwrap().as_int().unwrap();
        let job = infinity_storage::dao::industry::job(&scene.db,id).await.unwrap().unwrap();
        assert_eq!((job.product_type,job.runs,job.system,job.status),
            (Some(self.product),1,self.system,infinity_core::consts::INDUSTRY_JOB_STATUS_INSTALLED));
        assert!(job.completed.is_none(),"installation credit must precede completion");
        id
    }
}

/// Both zero-bounty and bountied NPCs use the ordinary spawn/death owner.
pub(super) async fn npc(scene: &Scene, system: i64, bounty: bool) -> i64 {
    use infinity_core::consts::{CATEGORY_ENTITY,dogma::{ATTR_ENTITY_KILL_BOUNTY,ATTR_STRUCTURE_HP}};
    let sde = scene.gateway.world.sde();
    let kind = sde.types.iter().filter(|t| t.category_id==Some(CATEGORY_ENTITY)
        && t.published==Some(true) && t.attribute(ATTR_STRUCTURE_HP).is_some_and(|hp| hp>0.0)
        && (t.attribute(ATTR_ENTITY_KILL_BOUNTY).unwrap_or(0.0)>0.0)==bounty)
        .min_by_key(|t|t.type_id).expect("natural NPC type for selected bounty class");
    let corp = sde.npc_corporations.iter().next().expect("SDE NPC corporation").corporation_id;
    let position = [crate::services::tests::fixture::space_arena_x(sde, system) + 1000.0, 0.0, 0.0];
    let tick = scene.gateway.world.with(system,|s|s.current_time()).await.unwrap();
    crate::services::combat::npc::spawn(&scene.db,&scene.gateway.world,system,kind,corp,position,tick,None)
        .await.unwrap()
}

pub(super) struct InsuredLoss {
    pub hull: Hull,
    pub rig: i64,
    pub rig_type: i32,
    pub rig_pre_damage:f64,
    pub rig_life_max:f64,
    pub rig_loss_increment:f64,
    pub cargo: i64,
    pub cargo_type: i32,
    pub payout: infinity_core::isk::IskAmount,
    pub expected: u64,
    pub remainder: infinity_core::binary_amount::rational::RationalAmount,
}
impl InsuredLoss {
    pub(super) async fn prepare(scene: &mut Scene, index: usize, hull:Hull) -> Self {
        use infinity_core::{binary_amount::{BinaryAmount,rational},consts::{CATEGORY_MODULE,FLAG_RIG_FIRST}};
        let sde = scene.gateway.world.sde();
        use infinity_core::consts::dogma::{ATTR_RIG_SLOTS,ATTR_UPGRADE_CAPACITY,ATTR_UPGRADE_COST};
        // Client dogma attrRigSize, shared with inventory/fitting/tests/apply.
        const RIG_SIZE:i32=1547;
        let ship_type=sde.types.get(hull.kind).unwrap();
        assert!(ship_type.fit_attribute(ATTR_RIG_SLOTS).is_some_and(|slots|slots>=1.0));
        let rig_type = sde.types.iter().filter(|t| t.published==Some(true)&&t.category_id==Some(CATEGORY_MODULE)
            && t.effects().iter().any(|effect| effect.effect_id==infinity_core::consts::dogma::EFFECT_RIG_SLOT)
            && ship_type.fit_attribute(ATTR_UPGRADE_CAPACITY).is_some_and(|capacity|capacity>=t.attribute(ATTR_UPGRADE_COST).unwrap_or(0.0))
            && ship_type.fit_attribute(RIG_SIZE).is_none_or(|size|size==0.0||size==t.attribute(RIG_SIZE).unwrap_or(0.0))
            && sde.prices.get(t.type_id).is_some_and(|price|price.average.is_finite()&&price.average>0.0))
            .min_by_key(|t|t.type_id).expect("positive retail-priced compatible rig for the pre-worn loss").type_id;
        let rig = infinity_storage::dao::items::creation::rookie_ship(&scene.db,rig_type,hull.actor,hull.ship,FLAG_RIG_FIRST).await.unwrap();
        let rig_life_max=sde.repairable_ship.max_life();
        let(rig_pre_damage,rig_loss_increment)=crate::services::repairable_ship::service_life::project_fixture::exhausting_wear(&sde.repairable_ship);
        assert_eq!(rig_pre_damage+rig_loss_increment,rig_life_max);
        assert!(infinity_storage::dao::items::service_life::set_if(&scene.db,
            infinity_storage::dao::repairable_ship::ItemId::new(rig).unwrap(),None,rig_pre_damage).await.unwrap());
        // Identically priced cargo is deliberately much larger than the loss
        // basis: crediting cargo cannot accidentally equal the frozen expectation.
        let cargo_type = rig_type;
        let cargo = infinity_storage::dao::items::transfers::insert(&scene.db,cargo_type,hull.actor,hull.ship,FLAG_CARGO,100).await.unwrap();
        let price = sde.prices.get(hull.kind).expect("selected hull retail price");
        let insurance_value = if price.adjusted!=0.0 { price.adjusted } else { price.average };
        assert!(insurance_value>0.0);
        let premium = insurance_value*(0.5-0.4)*0.5;
        let payout = infinity_core::isk::IskAmount::from_isk(infinity_economy::market::round2(insurance_value*0.5)).unwrap();
        let args = [marshal::Value::Int(hull.ship),marshal::Value::Float(premium)];
        let kwargs = marshal::Value::Dict(vec![]);
        let call = infinity_service::call::Call { request:None,service:"insuranceSvc",method:"InsureShip",
            args:&args,kwargs:&kwargs,bound:true,bind_params:None };
        assert_eq!(crate::services::dispatch(&mut scene.pilots[index].client,&call).await.unwrap(),marshal::Value::None);
        let entries = infinity_storage::dao::wallets::journal::list(&scene.db,hull.actor,Some(infinity_core::consts::ACCOUNT_CASH),infinity_storage::dao::wallets::journal::Period::Since(0)).await.unwrap();
        let premiums:Vec<_> = entries.iter().filter(|entry|entry.entry_type_id==19).collect();
        assert_eq!(premiums.len(),1);
        assert_eq!(premiums[0].amount,infinity_core::isk::IskAmount::from_isk(premium).unwrap().checked_neg().unwrap());
        assert_eq!(premiums[0].reference_id,-hull.system);
        assert_eq!(premiums[0].owner1,hull.actor);
        assert_eq!(premiums[0].owner2,infinity_core::consts::OWNER_SCC);
        let hull_price = BinaryAmount::from_f64(price.average).unwrap();
        let rig_price = BinaryAmount::from_f64(sde.prices.get(rig_type).unwrap().average).unwrap();
        let one = BinaryAmount::from_f64(1.0).unwrap();
        let exact = rational::loss_progress([(&hull_price,1),(&rig_price,1)],payout,&one).unwrap();
        let (expected,remainder) = rational::accumulate_capped(&Default::default(),&exact,u64::MAX).unwrap();
        assert!(expected>0);
        Self { hull,rig,rig_type,rig_pre_damage,rig_life_max,rig_loss_increment,cargo,cargo_type,payout,expected,remainder }
    }
}

pub(super) struct CapsuleLoss {
    pub hull: Hull,
    pub implant: i64,
    pub implant_type: i32,
    pub protected: i64,
    pub dormant: i64,
    pub without_implants: infinity_core::binary_amount::rational::RationalAmount,
    pub with_implants: infinity_core::binary_amount::rational::RationalAmount,
}
impl CapsuleLoss {
    pub(super) async fn prepare(scene: &Scene, index: usize) -> Self {
        use infinity_core::{binary_amount::{BinaryAmount,rational},consts::{CATEGORY_IMPLANT,GROUP_BOOSTER,FLAG_IMPLANT,FLAG_HANGAR,TYPE_CAPSULE,dogma::ATTR_NON_DESTRUCTIBLE}};
        let actor = scene.actor(index);
        let sde = scene.gateway.world.sde();
        let implant_type = sde.types.iter().filter(|t| t.published==Some(true) && t.category_id==Some(CATEGORY_IMPLANT)
            && t.group_id!=Some(GROUP_BOOSTER) && t.attribute(ATTR_NON_DESTRUCTIBLE).unwrap_or(0.0)==0.0
            && sde.prices.get(t.type_id).is_some_and(|p|p.average>0.0)).min_by_key(|t|t.type_id).unwrap().type_id;
        let implant = infinity_storage::dao::items::creation::rookie_ship(&scene.db,implant_type,actor,scene.station,FLAG_HANGAR).await.unwrap();
        assert!(infinity_storage::dao::items::brain::install(&scene.db,implant,actor,scene.station,FLAG_HANGAR,FLAG_IMPLANT,1,None,None,None).await.unwrap());
        let protected = infinity_storage::dao::items::creation::rookie_ship(&scene.db,implant_type,actor,scene.station,FLAG_HANGAR).await.unwrap();
        assert!(infinity_storage::dao::items::brain::install(&scene.db,protected,actor,scene.station,FLAG_HANGAR,FLAG_IMPLANT,2,None,None,None).await.unwrap());
        infinity_storage::dao::items::dogma::set_override(&scene.db,protected,ATTR_NON_DESTRUCTIBLE,1.0).await.unwrap();
        let clone:i64 = scene.db.query_one("INSERT INTO game.jump_clones(owner_id,location_id) VALUES($1,$2) RETURNING clone_id",
            &[&actor,&scene.station]).await.unwrap().get("clone_id");
        let dormant = infinity_storage::dao::items::creation::rookie_ship(&scene.db,implant_type,actor,actor,FLAG_IMPLANT).await.unwrap();
        scene.db.execute("UPDATE game.items SET jump_clone_id=$2,brain_slot=1 WHERE item_id=$1",&[&dormant,&clone]).await.unwrap();
        let hull = Hull::allocate(scene,index,TYPE_CAPSULE).await;
        let hull_price = BinaryAmount::from_f64(sde.prices.get(TYPE_CAPSULE).map_or(0.0,|p|p.average)).unwrap();
        let implant_price = BinaryAmount::from_f64(sde.prices.get(implant_type).unwrap().average).unwrap();
        let scalar = BinaryAmount::from_f64(1.0).unwrap();
        let without_implants = rational::loss_progress([(&hull_price,1)],infinity_core::isk::IskAmount::ZERO,&scalar).unwrap();
        let with_implants = rational::loss_progress([(&hull_price,1),(&implant_price,1)],infinity_core::isk::IskAmount::ZERO,&scalar).unwrap();
        Self { hull,implant,implant_type,protected,dormant,without_implants,with_implants }
    }
}

pub(super) struct Salvage {
    pub wreck:i64,
    cx:crate::services::combat::Ctx,
    cycle:crate::services::effects::tests::fixture::SalvageCycle,
}
impl Salvage {
    pub(super) async fn prepare(scene:&Scene,hull:&Hull)->Self {
        use infinity_core::consts::{CATEGORY_MODULE,GROUP_WRECK,FLAG_HI_SLOT_FIRST,dogma::{EFFECT_SALVAGING,ATTR_ACCESS_DIFFICULTY_BONUS,ATTR_SCAN_RESOLUTION}};
        use crate::services::effects::{registry,tests::fixture};
        let sde=scene.gateway.world.sde();
        let kind=sde.types.iter().find(|t|t.category_id==Some(CATEGORY_MODULE)
            &&t.effects().iter().any(|effect|effect.effect_id==EFFECT_SALVAGING)).unwrap().type_id;
        let module=infinity_storage::dao::items::creation::rookie_ship(&scene.db,kind,hull.actor,hull.ship,FLAG_HI_SLOT_FIRST).await.unwrap();
        scene.db.execute("UPDATE game.items SET online=true WHERE item_id=$1",&[&module]).await.unwrap();
        infinity_storage::dao::items::dogma::set_override(&scene.db,module,ATTR_ACCESS_DIFFICULTY_BONUS,1000.0).await.unwrap();
        infinity_storage::dao::items::dogma::set_override(&scene.db,hull.ship,ATTR_SCAN_RESOLUTION,1_000_000.0).await.unwrap();
        hull.admit(scene).await;
        let wreck_type=sde.types.iter().filter(|t|t.group_id==Some(GROUP_WRECK))
            .min_by_key(|t|t.type_id).unwrap().type_id;
        let position=scene.gateway.world.with(hull.system,{let ship=hull.ship;move|s|{
            let mut position=s.sample_position(ship).expect("the newly admitted salvage hull must have a real position");
            position[0]+=50.0;position
        }}).await.unwrap();
        let wreck=crate::services::combat::groups_health::wreck::spawn_wreck(&scene.db,&scene.gateway.world,hull.system,
            wreck_type,hull.actor,scene.corporation,position,None,None).await.unwrap();
        let notify=scene.pilots.iter().find(|p|p.ids.character==hull.actor).unwrap().client.notify_tx.clone();
        let cx=crate::services::combat::Ctx {db:scene.db.clone(),world:scene.gateway.world.clone(),notify,
            char_id:hull.actor,ship_id:hull.ship,system_id:hull.system};
        crate::services::combat::targeting_charges::add_target_ctx(&cx,wreck,true).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10),async {
            while !crate::services::combat::targeting_charges::targets_of(hull.actor).contains(&wreck) {
                assert!(scene.gateway.world.after(hull.system,100).await);
            }
        }).await.expect("real salvage target lock");
        let generation=Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let mut state=crate::services::combat::state();
            state.active.insert(module,crate::services::combat::ActiveModule{char_id:hull.actor,stop:generation.clone(),forced_inactive:false});
            state.activation_generation.insert(module,generation.clone());
        }
        let effect=registry::resolve(sde,EFFECT_SALVAGING).unwrap();
        let cycle=fixture::SalvageCycle::capture(&cx,module,kind,wreck,effect,generation).await;
        Self{wreck,cx,cycle}
    }
    pub(super) async fn finish(&mut self) {
        self.cycle.finish(&self.cx).await.unwrap();
        assert!(self.cx.world.with(self.cx.system_id,{let wreck=self.wreck;move |s|s.ball(wreck).is_none()}).await.unwrap(),
            "actual successful salvage retires the wreck");
        self.cycle.finish(&self.cx).await.unwrap();
    }
}

pub(super) async fn npc_loss(scene:&Scene,hull:&Hull,npc:i64) {
    let (ship,system)=(hull.ship,hull.system);
    let db=scene.db.clone();
    let (_,receipt)=scene.gateway.world.with(system,move|s|{
        let facts=s.prepare_body_combat_source(npc,None,None,None,infinity_service::facts::FactOrigin::Natural,
            move|s|s.is_npc(npc)).unwrap();
        let source=crate::services::combat::damage::DamageSource{attacker_ball_id:Some(npc),
            source_ship_id:Some(npc),source_ship_type:Some(facts.entity.type_id),facts:Some(facts),..Default::default()};
        crate::services::combat::damage::apply_flat_damage_in_actor(s,&db,system,ship,1.0e12,source).unwrap().unwrap()
    }).await.unwrap();
    receipt.expect("actual NPC-caused loss settlement").await.unwrap().unwrap();
}
