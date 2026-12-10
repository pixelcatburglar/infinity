//! Typed cold-fit snapshots from game items, charges, banks and character inputs.
//! No client policy or JSON encoding: the runtime builds the same dogma nodes.
use super::{Module, Drone};
use crate::{Executor, Error};
use crate::dao::{items::{brain::BrainItem, charges::Charge}, skills::{training::Skill, expert_systems::ExpertSystem}};
use infinity_core::consts::*;

#[derive(Default)]
pub struct Snapshot {
    pub ship_type: i32,
    pub modules: Vec<Module>,
    pub brain: Vec<BrainItem>,
    pub drones: Vec<Drone>,
    pub charges: Vec<Charge>,
    pub pending: std::collections::HashSet<i32>,
    pub banks: std::collections::HashMap<i64, i64>,
    pub overrides: Vec<(i64, i32, f64, bool)>,
}

/// One statement retains the original row predicates, including expired brain
/// exclusion and owner-scoped drones. Override candidates include the character
/// only when it has a real, non-dormant game.items row.
pub async fn load(ex: &(impl Executor + ?Sized), ship: i64, owner: Option<i64>, at: i64) -> Result<Snapshot, Error> {
    let rows = ex.query("WITH candidates AS (
        SELECT 0 AS kind, item_id,type_id,flag_id,online,quantity,brain_slot,brain_activated_at,brain_expires_at,brain_effect_ids FROM game.items WHERE item_id=$1
        UNION ALL SELECT 1, item_id,type_id,flag_id,online,quantity,brain_slot,brain_activated_at,brain_expires_at,brain_effect_ids FROM game.items WHERE location_id=$1 AND
            (flag_id BETWEEN $4 AND $5 OR flag_id BETWEEN $6 AND $7 OR flag_id BETWEEN $8 AND $9 OR flag_id=$10)
        UNION ALL SELECT 2, item_id,type_id,flag_id,online,quantity,brain_slot,brain_activated_at,brain_expires_at,brain_effect_ids FROM game.items WHERE owner_id=$2 AND location_id=$2 AND flag_id IN ($11,$12) AND jump_clone_id IS NULL
            AND (flag_id<>$11 OR ((brain_activated_at IS NULL OR brain_activated_at<=$3) AND (brain_expires_at IS NULL OR brain_expires_at>$3)))
        UNION ALL SELECT 3, item_id,type_id,flag_id,online,quantity,brain_slot,brain_activated_at,brain_expires_at,brain_effect_ids FROM game.items WHERE owner_id=$2 AND location_id=$1 AND flag_id=$13
    ), result AS (
        SELECT kind, item_id, type_id, flag_id, COALESCE(online,false) AS online, quantity,
            brain_slot, brain_activated_at, brain_expires_at, brain_effect_ids,
            NULL::integer AS attribute_id, NULL::double precision AS value, false AS cargo_unlimited, NULL::bigint AS master_id, NULL::bigint AS binding_owner FROM candidates
        UNION ALL SELECT 4, NULL, type_id, flag_id, NULL, quantity, NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,binding_owner FROM game.module_charges WHERE ship_id=$1
        UNION ALL SELECT 5, NULL,NULL,flag_id,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL FROM game.pending_reloads WHERE ship_id=$1 AND $1>0
        UNION ALL SELECT 6,b.slave_id,NULL,i.flag_id,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,b.master_id,NULL FROM game.weapon_banks b JOIN game.items i ON i.item_id=b.slave_id WHERE b.ship_id=$1 AND EXISTS (SELECT 1 FROM candidates WHERE kind=1)
        UNION ALL SELECT 7,a.item_id,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,a.attribute_id,a.value,a.cargo_unlimited,NULL,NULL
            FROM game.item_attributes a JOIN game.items i ON i.item_id=a.item_id WHERE i.jump_clone_id IS NULL AND
            (a.item_id=$1 OR a.item_id=$2 OR a.item_id IN (SELECT item_id FROM candidates))
    ) SELECT kind,item_id,type_id,flag_id,online,quantity,brain_slot,brain_activated_at,brain_expires_at,brain_effect_ids,attribute_id,value,cargo_unlimited,master_id,binding_owner FROM result ORDER BY kind,item_id,attribute_id", &[&ship,&owner,&at,&FLAG_FITTING_FIRST,&FLAG_FITTING_LAST,&FLAG_RIG_FIRST,&FLAG_RIG_LAST,&FLAG_SUBSYSTEM_FIRST,&FLAG_SUBSYSTEM_LAST,&FLAG_HIDDEN_MODIFIERS,&FLAG_BOOSTER,&FLAG_IMPLANT,&FLAG_DRONE_BAY]).await?;
    let mut snapshot = Snapshot::default();
    for row in &rows {
        match row.get::<_, i32>("kind") {
            0 => snapshot.ship_type = row.get("type_id"),
            1 => snapshot.modules.push(Module::from_row(row)),
            2 => snapshot.brain.push(BrainItem::from_row(row)),
            3 => snapshot.drones.push(Drone::from_row(row)),
            4 => snapshot.charges.push(Charge::from_row(row)),
            5 => { snapshot.pending.insert(row.get("flag_id")); }
            6 => { snapshot.banks.insert(row.get("item_id"), row.get("master_id")); }
            7 => snapshot.overrides.push((row.get("item_id"),row.get("attribute_id"),row.get("value"),row.get("cargo_unlimited"))),
            _ => unreachable!("snapshot kind is defined by the statement"),
        }
    }
    Ok(snapshot)
}

#[derive(Default)]
pub struct Character {
    pub trained: Vec<Skill>,
    pub installations: Vec<ExpertSystem>,
    pub bases: Option<Vec<i32>>,
    pub bloodline: Option<i32>,
    pub race_id: i32,
    pub clone_grade: Option<i16>,
    pub grace_until: Option<i64>,
}

/// Supplied training/installations bypass only their reads, not character bases.
pub async fn character(ex: &(impl Executor + ?Sized), owner: i64, at: i64, supplied: bool) -> Result<Character, Error> {
    let rows = ex.query("SELECT 0 AS kind, NULL::integer AS type_id,NULL::integer AS level,NULL::bigint AS skill_points,NULL::bigint AS installed_at,NULL::bigint AS expires_at,r.bases,c.bloodline_id,c.race_id,g.grade AS clone_grade,g.grace_until FROM game.characters c LEFT JOIN game.character_respec r USING(character_id) LEFT JOIN game.account_clone_grades g ON g.user_id=c.user_id WHERE c.character_id=$1
        UNION ALL SELECT 1,type_id,level,skill_points,NULL,NULL,NULL,NULL,NULL,NULL,NULL FROM game.skills WHERE character_id=$1 AND NOT $3
        UNION ALL SELECT 2,type_id,NULL,NULL,installed_at,expires_at,NULL,NULL,NULL,NULL,NULL FROM game.character_expert_systems WHERE character_id=$1 AND installed_at<=$2 AND expires_at>$2 AND NOT $3 ORDER BY kind,type_id", &[&owner,&at,&supplied]).await?;
    let mut result = Character::default();
    for row in rows {
        match row.get::<_, i32>("kind") {
            0 => { result.bases=row.get("bases"); result.bloodline=Some(row.get("bloodline_id")); result.race_id=row.get("race_id"); result.clone_grade=row.get("clone_grade"); result.grace_until=row.get("grace_until"); }
            1 => result.trained.push(Skill { type_id:row.get("type_id"), level:row.get("level"), skill_points:row.get("skill_points") }),
            2 => result.installations.push(ExpertSystem { character_id:owner,type_id:row.get("type_id"),installed_at:row.get("installed_at"),expires_at:row.get("expires_at") }),
            _ => unreachable!("character kind is defined by the statement"),
        }
    }
    Ok(result)
}
