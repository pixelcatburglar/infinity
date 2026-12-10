//! Read-only spawn diagnostics consumed by `abyssal_npc_spawn_tool.py`.
//! Uses the same roster generator and Vila plan as live rooms. Names and costs
//! are server-authored policy; empty tags mean no tags, not fabricated SDE IDs.
use std::collections::BTreeMap;
use anyhow::{ensure,Context};
use rand::{SeedableRng,rngs::StdRng};
use serde::{Serialize,Deserialize};
use super::model::*;

/// Client repetitions_selector options, bounded at the RPC boundary and here.
const REPETITIONS:[i64;5]=[1,5,10,20,50];
/// Authored behavior identifiers, not recovered private behavior-table IDs.
const COMBAT_BEHAVIOR:i64=0;
const SUPPORT_BEHAVIOR:i64=1;
/// SHA-256 hexadecimal prefix consumed as a 64-bit deterministic diagnostic seed.
const SEED_HEX_DIGITS:usize=16;
const HEX_BITS:u32=4;

#[derive(Clone,Debug,Serialize,Deserialize)]
pub(crate) struct SpawnReport {
    pub difficulty_tier:i64,pub spawn_table_id:i64,
    pub average_spawn_points:f64,pub average_spent_points:f64,
    pub average_remaining_points:f64,pub average_number_of_npcs:f64,
    pub unsupported_tag_names:String,pub unsupported_tags:Vec<i64>,pub spawns:Vec<SpawnReportEntry>,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub(crate) struct SpawnReportEntry {
    pub npc_fleet_type_name:String,pub npc_fleet_type_id:i64,
    pub group_behavior_name:String,pub group_behavior_id:i64,
    pub spawn_points:i64,pub spent_points:i64,pub remaining_points:i64,
    pub npc_fleet_spawn_tag_names:String,pub npc_fleet_spawn_tags:Vec<i64>,pub npcs:Vec<SpawnNpc>,
}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub(crate) struct SpawnNpc {
    pub type_id:i32,pub quantity:i64,pub behavior_name:String,pub behavior_id:i64,
    pub cost:i64,pub total_cost:i64,pub npc_tag_names:String,pub npc_tags:Vec<i64>,pub weight:i64,
}

pub(crate) fn diagnostic_seed(version:&str,fingerprint:&[u8;32],tier:i64,table:i64,repetitions:i64)->u64 {
    let digest=infinity_core::hash::sha256_hex_chunks([version.as_bytes(),fingerprint.as_slice(),&tier.to_le_bytes(),&table.to_le_bytes(),&repetitions.to_le_bytes()]);
    digest.bytes().take(SEED_HEX_DIGITS).fold(0,|seed,digit| (seed<<HEX_BITS)|u64::from(if digit.is_ascii_digit(){digit-b'0'}else{digit-b'a'+10}))
}
impl CompiledAbyssContent {
    pub(crate) fn generate_spawn_report(&self,tier:i64,table:i64,repetitions:i64,seed:u64)->anyhow::Result<SpawnReport> {
        ensure!(REPETITIONS.contains(&repetitions),"invalid report repetitions");
        ensure!(tier>=0&&(tier as usize)<self.definitions.budgets.len(),"invalid report tier");
        let family=self.definitions.families.iter().find(|f|f.id==table).context("unknown spawn table")?;
        let budget=self.definitions.budgets[tier as usize];
        let mut rng=StdRng::seed_from_u64(seed);
        let mut report=SpawnReport {difficulty_tier:tier,spawn_table_id:table,average_spawn_points:budget as f64,average_spent_points:0.0,average_remaining_points:0.0,average_number_of_npcs:0.0,unsupported_tag_names:String::new(),unsupported_tags:Vec::new(),spawns:Vec::with_capacity(repetitions as usize)};
        for _ in 0..repetitions {
            let (npcs,spent)=self.draw_roster(family,tier,budget,&mut rng)?;
            let mut room=RoomPlan {ordinal:1,layout_id:self.definitions.layouts[0].id,arrival:[0.0;3],exit:[0.0;3],family_id:table,budget,spent,remaining:budget-spent,npcs,objects:Vec::new()};
            super::geometry::place_npcs(self,&self.definitions.layouts[0],&mut room,tier)?;
            let mut rows:BTreeMap<i32,SpawnNpc>=BTreeMap::new();
            for npc in &room.npcs {
                let behavior_id=if npc.behavior=="support"{SUPPORT_BEHAVIOR}else{COMBAT_BEHAVIOR};
                let row=rows.entry(npc.type_id).or_insert_with(||SpawnNpc {type_id:npc.type_id,quantity:0,behavior_name:npc.behavior.clone(),behavior_id,cost:npc.cost,total_cost:0,npc_tag_names:String::new(),npc_tags:Vec::new(),weight:npc.weight});
                row.quantity+=1; row.total_cost+=npc.cost;
            }
            report.average_spent_points+=spent as f64;
            report.average_remaining_points+=(budget-spent) as f64;
            report.average_number_of_npcs+=room.npcs.len() as f64;
            report.spawns.push(SpawnReportEntry {npc_fleet_type_name:family.name.clone(),npc_fleet_type_id:family.id,group_behavior_name:family.name.clone(),group_behavior_id:family.id,spawn_points:budget,spent_points:spent,remaining_points:budget-spent,npc_fleet_spawn_tag_names:String::new(),npc_fleet_spawn_tags:Vec::new(),npcs:rows.into_values().collect()});
        }
        report.average_spent_points/=repetitions as f64;
        report.average_remaining_points/=repetitions as f64;
        report.average_number_of_npcs/=repetitions as f64;
        Ok(report)
    }
}
