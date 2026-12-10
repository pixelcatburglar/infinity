//! Pure frozen encounter draws shared by live runs and GM diagnostics.
//! The NPC spawn tool reads these authored budgets; SDE remains combat authority.
//! No actors, identifiers, database operations or Lua execution occur here.
use anyhow::{ensure, Context};
use rand::{RngExt, SeedableRng};
use rand::rngs::StdRng;
use super::model::*;
use super::geometry;

/// Percent denominator used by authored optional loot probabilities.
const PERCENT: i64 = 100;
/// One-based room ordinals in the client Abyss location notification.
const FIRST_ROOM: i64 = 1;

pub(super) fn choose<'a, T>(values: &'a [T], rng: &mut StdRng) -> &'a T {
    &values[rng.random_range(0..values.len())]
}
fn weighted<'a>(values: &[&'a Candidate], rng: &mut StdRng) -> &'a Candidate {
    let mut draw = rng.random_range(0..values.iter().map(|c| c.weight).sum::<i64>());
    for candidate in values { if draw < candidate.weight { return candidate; } draw -= candidate.weight; }
    unreachable!("positive compiled candidate weights")
}

impl CompiledAbyssContent {
    pub(crate) fn filament(&self, tier: i64, weather: i64) -> Option<i32> {
        self.filaments.iter().find(|f| f.tier == tier && f.weather == weather).map(|f| f.type_id)
    }
    pub(crate) fn generate_run(&self, mode_id: i64, tier: i64, weather: i64, seed: u64) -> anyhow::Result<RunPlan> {
        let d = &self.definitions;
        let mode = d.modes.iter().find(|m| m.id == mode_id).context("unknown Abyss mode")?;
        ensure!(tier >= 0 && (tier as usize) < d.budgets.len(), "unknown Abyss tier");
        let weather_index = d.environment.weather_ids.iter().position(|id| *id == weather).context("unknown weather")?;
        let mut rng = StdRng::seed_from_u64(seed);
        let stage = *choose(&d.stages[tier as usize], &mut rng);
        let mut rooms = Vec::with_capacity(d.room_extra.len());
        for (room_index, extra) in d.room_extra.iter().enumerate() {
            let budget = d.budgets[tier as usize] + extra;
            let eligible: Vec<_> = d.families.iter().filter(|f| family_eligible(f,tier,budget)).collect();
            let family = *choose(&eligible, &mut rng);
            let layout = choose(&d.layouts, &mut rng);
            let (npcs, spent) = self.draw_roster(family,tier,budget,&mut rng)?;
            let mut room = RoomPlan { ordinal: room_index as i64 + FIRST_ROOM, layout_id: layout.id,
                arrival: geometry::rotate(d.geometry.arrival,layout), exit: geometry::rotate(d.geometry.exit,layout),
                family_id: family.id, budget, spent, remaining: budget-spent, npcs, objects: Vec::new() };
            geometry::place_npcs(self,layout,&mut room,tier)?;
            let e = &d.environment;
            room.objects.push(ObjectPlan { kind:ObjectKind::Weather, type_id:e.weather_types[weather_index][stage as usize-1],position:[0.0;3],loot:Vec::new() });
            let first = rng.random_range(0..e.cloud_types.len());
            let other = rng.random_range(0..e.cloud_types.len()-1);
            let second = if other >= first { other+1 } else { other };
            for (slot, family) in [first,second].into_iter().enumerate() {
                room.objects.push(ObjectPlan { kind:ObjectKind::Cloud,type_id:e.cloud_types[family][e.size_by_tier[tier as usize]],position:geometry::rotate(d.geometry.environment[slot],layout),loot:Vec::new() });
            }
            for (slot,kind,type_id) in [(2,ObjectKind::Pylon,e.pylons[tier as usize]),(3,ObjectKind::Suppressor,e.suppressors[tier as usize])] {
                if let Some(type_id) = type_id { room.objects.push(ObjectPlan {kind,type_id,position:geometry::rotate(d.geometry.environment[slot],layout),loot:Vec::new()}); }
            }
            room.objects.push(ObjectPlan {kind:ObjectKind::Gate,type_id:if room_index+1 == d.room_extra.len(){e.final_gate}else{e.internal_gate},position:room.exit,loot:Vec::new()});
            let cache = self.draw_loot(tier,mode.keys,false,&mut rng)?;
            room.objects.push(ObjectPlan {kind:ObjectKind::Cache,type_id:e.cache_by_mode[d.modes.iter().position(|m|m.id==mode_id).context("mode index")?],position:geometry::rotate(d.geometry.cache,layout),loot:cache});
            for position in &d.geometry.extraction { room.objects.push(ObjectPlan {kind:ObjectKind::Extraction,type_id:e.extraction_type,position:geometry::rotate(*position,layout),loot:self.draw_loot(tier,mode.keys,true,&mut rng)?}); }
            geometry::validate_room(self,&room)?;
            rooms.push(room);
        }
        Ok(RunPlan { version:d.version.clone(),seed,mode_id,tier,weather,weather_stage:stage,rooms })
    }

    pub(super) fn draw_roster(&self, family: &Family, tier: i64, budget: i64, rng: &mut StdRng) -> anyhow::Result<(Vec<NpcPlan>,i64)> {
        ensure!(family_eligible(family,tier,budget), "family {} unavailable at tier {tier}",family.id);
        let eligible = |c: &&Candidate| c.minimum_tier <= tier && c.cost <= budget;
        let leaders:Vec<_> = family.leaders.iter().filter(eligible).filter(|c|!c.support).collect();
        let leader = weighted(&leaders,rng);
        let mut roots = vec![leader];
        let mut spent = leader.cost;
        let mut support = 0;
        let mut controllers = i64::from(leader.controller);
        while (roots.len() as i64) < self.definitions.max_roots {
            let candidates:Vec<_> = family.leaders.iter().chain(&family.pool).filter(|c|
                c.minimum_tier <= tier && c.cost <= budget-spent
                && (!c.controller || controllers < self.definitions.max_controllers)
                && (!c.support || (support+1)*self.definitions.support_divisor <= roots.len() as i64+self.definitions.support_divisor)).collect();
            if candidates.is_empty() { break; }
            let chosen = weighted(&candidates,rng);
            support += i64::from(chosen.support);
            controllers += i64::from(chosen.controller);
            spent += chosen.cost;
            roots.push(chosen);
        }
        let npcs = roots.into_iter().map(|c|NpcPlan {type_id:c.type_id,position:[0.0;3],required:true,controller_slot:None,cost:c.cost,behavior:c.behavior.clone(),tags:c.tags.clone(),weight:c.weight}).collect();
        Ok((npcs,spent))
    }
    fn draw_loot(&self, tier:i64, factor:i64, extraction:bool, rng:&mut StdRng)->anyhow::Result<Vec<LootPlan>> {
        let p=&self.definitions.loot;
        let index=tier as usize;
        let mut loot:Vec<_>=p.guaranteed.iter().filter(|l|!extraction||l.extraction).map(|l|LootPlan {type_id:l.type_id,quantity:if extraction{(l.quantities[index]/p.extraction_divisor).max(1)*factor}else{l.quantities[index]*factor},blueprint:None}).collect();
        if extraction { return Ok(loot); }
        if rng.random_range(0..PERCENT)<p.filament_chance[index] {
            let weather=*choose(&self.definitions.environment.weather_ids,rng);
            let tier=if tier>0 && rng.random_bool(0.5){tier-1}else{tier};
            loot.push(LootPlan {type_id:self.filament(tier,weather).context("compiled filament missing")?,quantity:factor,blueprint:None});
        }
        if rng.random_range(0..PERCENT)<p.blueprint_chance[index] { loot.push(LootPlan {type_id:*choose(&p.blueprint_pools[index],rng),quantity:1,blueprint:Some(BlueprintCopy {runs:1,material_efficiency:0,time_efficiency:0})}); }
        if rng.random_range(0..PERCENT)<p.mutaplasmid_chance[index] { loot.push(LootPlan {type_id:*choose(&p.mutaplasmids,rng),quantity:1,blueprint:None}); }
        Ok(loot)
    }
}
pub(super) fn family_eligible(family:&Family,tier:i64,budget:i64)->bool {
    family.minimum_tier<=tier && family.leaders.iter().any(|c|!c.support&&c.minimum_tier<=tier&&c.cost<=budget)
}
