//! Startup compilation and authenticated retained-projection reopening.
//! Mirrors ordinary Abyss mode and weather selection, not private distributions.
//! New content requires the real loaded SDE; reopening uses the original typed
//! projection from the existing authenticated package registry, never today's SDE.
use std::collections::{BTreeMap,BTreeSet};
use anyhow::{ensure,Context};
use infinity_config::lua::LuaConfig;
use infinity_core::consts::dogma::{ATTR_SHIELD_CHARGE,ATTR_SHIELD_CAPACITY,ATTR_ARMOR_DAMAGE,ATTR_ARMOR_HP,ATTR_HULL_DAMAGE,ATTR_WARFARE_BUFF_IDS,ATTR_WARFARE_BUFF_VALUES};
use infinity_sde::Sde;
use mlua::Lua;
use super::{geometry,model::*};

/// Authored ordinary content catalogue dimensions, independent of sampled draws.
const EXPECTED_MODES:usize=3;
/// Client common.constants.DIFFICULTY_TIERS.
const EXPECTED_TIERS:usize=7;
/// Client common.constants.WEATHER_TYPE_IDS.
const EXPECTED_WEATHERS:usize=5;
/// The ordinary encounter has three independently leased rooms.
const EXPECTED_ROOMS:usize=3;
/// Ordinary spawn-tool family catalogue, excluding PvP and Roguelike.
const EXPECTED_FAMILIES:usize=24;
/// Authored three geometry families with five rotations each.
const EXPECTED_LAYOUTS:usize=15;

pub(crate) fn compile(lua:&Lua,source:&[u8],data:&[u8],version:&str,config:&LuaConfig,sde:Option<&Sde>)->mlua::Result<CompiledAbyssContent> {
    let result=(||->anyhow::Result<_>{
        if let Some(sde)=sde {
            let d:Definitions=serde_json::from_slice(data)?;
            ensure!(d.version==version,"Abyss version mismatch");
            validate_definitions(&d)?;
            let source=std::str::from_utf8(source)?;
            let wrapper=format!(r#"local input=...; local exports=(function() {source} end)();
                if type(exports)~='table' or type(exports.Compile)~='function' then error('invalid Abyss exports') end
                for key in pairs(exports) do if key~='Compile' then error('unknown Abyss export') end end
                return exports.Compile(input)"#);
            let input=lua.create_table()?;
            input.set("version",version)?;
            input.set("provenance",d.provenance.as_str())?;
            let output:mlua::Value=super::super::policy::run_closed(lua,&wrapper,config,(input,),None)?;
            let mlua::Value::String(output)=output else {anyhow::bail!("invalid Abyss Compile result")};
            ensure!(output.to_str()?.as_ref()==version,"Abyss policy changed version");
            let mut compiled=resolve(d,sde)?;
            validate_complete(&mut compiled)?;
            Ok(compiled)
        } else {
            let mut compiled:CompiledAbyssContent=serde_json::from_slice(data)?;
            ensure!(compiled.definitions.version==version,"retained Abyss version mismatch");
            validate_definitions(&compiled.definitions)?;
            validate_complete(&mut compiled)?;
            Ok(compiled)
        }
    })();
    result.map_err(mlua::Error::external)
}
pub(crate) fn retained_data(content:&CompiledAbyssContent)->mlua::Result<Vec<u8>> {
    serde_json::to_vec(content).map_err(mlua::Error::external)
}
fn validate_definitions(d:&Definitions)->anyhow::Result<()> {
    ensure!(d.provenance=="server-authored"&&!d.version.is_empty(),"Abyss provenance/version");
    ensure!(d.modes.len()==EXPECTED_MODES&&d.budgets.len()==EXPECTED_TIERS&&d.stages.len()==EXPECTED_TIERS&&d.room_extra.len()==EXPECTED_ROOMS&&d.environment.weather_ids.len()==EXPECTED_WEATHERS&&d.families.len()==EXPECTED_FAMILIES&&d.layouts.len()==EXPECTED_LAYOUTS,"incomplete Abyss catalogue");
    ensure!(d.max_roots>0&&d.max_controllers>0&&d.max_controllers<=d.max_roots&&d.support_divisor>0,"invalid root caps");
    ensure!(!d.geometry.npc_z.is_empty()&&d.geometry.environment.len()==4&&d.geometry.extraction.len()==2,"incomplete geometry");
    ensure!(d.geometry.npc_z.iter().all(|v|v.is_finite())&&d.child_offsets.iter().flatten().all(|v|v.is_finite()),"nonfinite geometry");
    ensure!(d.children_by_tier.len()==EXPECTED_TIERS&&d.children_by_tier.iter().all(|n|*n>0&&*n as usize<=d.child_offsets.len()),"invalid child schedule");
    let e=&d.environment;
    ensure!(e.weather_types.len()==EXPECTED_WEATHERS&&e.weather_types.iter().all(|s|s.len()==3)&&e.cloud_types.len()==3&&e.cloud_types.iter().all(|s|s.len()==3)&&e.size_by_tier.len()==EXPECTED_TIERS&&e.size_by_tier.iter().all(|s|*s<3)&&e.pylons.len()==EXPECTED_TIERS&&e.suppressors.len()==EXPECTED_TIERS&&e.cache_by_mode.len()==EXPECTED_MODES,"incomplete environment");
    ensure!(d.budgets.iter().all(|b|*b>0)&&d.room_extra.iter().all(|v|*v>=0)&&d.stages.iter().all(|s|!s.is_empty()&&s.iter().all(|v|(1..=3).contains(v))),"invalid budget/stages");
    let mut families=BTreeSet::new();
    for f in &d.families {
        ensure!(families.insert(f.id)&&!f.leaders.is_empty()&&f.minimum_tier>=0&&f.minimum_tier<EXPECTED_TIERS as i64,"invalid family");
        let mut types=BTreeSet::new();
        for c in f.leaders.iter().chain(&f.pool) {
            ensure!(types.insert(c.type_id)&&c.cost>0&&c.weight>0&&c.minimum_tier>=0&&c.minimum_tier<EXPECTED_TIERS as i64,"invalid candidate {} in family {}",c.type_id,f.id);
        }
        ensure!(f.leaders.iter().any(|c|!c.support),"support-only family");
    }
    let mut layouts=BTreeSet::new();
    ensure!(d.layouts.iter().all(|l|layouts.insert(l.id)&&l.rotation_degrees.is_finite()&&l.npc_radius.is_finite()&&l.npc_radius>0.0),"invalid layouts");
    let p=&d.loot;
    ensure!(p.extraction_divisor>0&&p.blueprint_pools.len()==EXPECTED_TIERS&&!p.mutaplasmids.is_empty(),"invalid loot pools");
    for chances in [&p.filament_chance,&p.blueprint_chance,&p.mutaplasmid_chance] {ensure!(chances.len()==EXPECTED_TIERS&&chances.iter().all(|c|(0..=100).contains(c)),"invalid loot chance");}
    ensure!(p.guaranteed.iter().all(|g|g.quantities.len()==EXPECTED_TIERS&&g.quantities.iter().all(|q|*q>0)),"invalid guaranteed loot");
    ensure!((0..EXPECTED_TIERS).all(|t|p.blueprint_chance[t]==0||!p.blueprint_pools[t].is_empty()),"missing BPC pool");
    let b=&d.boundary;
    ensure!(b.safe_radius.is_finite()&&b.safe_radius>0.0&&b.warning_radius>b.safe_radius&&b.lethal_radius>b.warning_radius&&b.lethal_radius.is_finite()&&b.warning_damage.iter().chain(&b.outer_damage).all(|v|v.is_finite()&&*v>=0.0),"invalid boundary");
    let mut modes=BTreeSet::new();
    ensure!(d.modes.iter().all(|m|modes.insert(m.id)&&m.keys>0&&m.max_pilots>0),"invalid modes");
    let a=&d.admission;
    ensure!(a.run_duration_seconds>0&&a.trace_lifetime_seconds>0&&a.transition_delay_ms>0&&a.gate_range.is_finite()&&a.gate_range>0.0&&a.deployment_exclusion_range.is_finite()&&a.deployment_exclusion_range>0.0,"invalid admission");
    Ok(())
}
fn resolve(d:Definitions,sde:&Sde)->anyhow::Result<CompiledAbyssContent> {
    for l in &d.layouts {ensure!(sde.dungeons.get(l.id).is_some_and(|m|m.archetype==Some(d.archetype)),"missing Abyss dungeon archetype {}",l.id);}
    validate_environment(&d.environment,sde)?;
    let mut required:BTreeSet<i32>=d.families.iter().flat_map(|f|f.leaders.iter().chain(&f.pool)).map(|c|c.type_id).collect();
    required.insert(d.child_type);
    required.insert(d.admission.entrance_type);
    let e=&d.environment;
    required.extend(e.weather_types.iter().flatten().chain(e.cloud_types.iter().flatten()).copied());
    required.extend(e.pylons.iter().chain(&e.suppressors).flatten().copied());
    required.extend([e.internal_gate,e.final_gate,e.extraction_type]);
    required.extend(e.cache_by_mode.iter().copied());
    required.extend(d.loot.guaranteed.iter().map(|g|g.type_id));
    required.extend(d.loot.blueprint_pools.iter().flatten().chain(&d.loot.mutaplasmids).copied());
    let mut filaments=Vec::new();
    for tier in 0..EXPECTED_TIERS as i64 {for weather in &e.weather_ids {
        let candidates:Vec<_>=sde.types.iter().filter(|ty|ty.published==Some(true)&&ty.group_id==Some(d.admission.filament_group)&&ty.attribute(d.loot.filament_tier_attribute)==Some(tier as f64)&&ty.attribute(d.loot.filament_weather_attribute)==Some(*weather as f64)).collect();
        ensure!(candidates.len()==1,"filament tier {tier} weather {weather} missing/ambiguous");
        filaments.push(Filament {tier,weather:*weather,type_id:candidates[0].type_id});
        required.insert(candidates[0].type_id);
    }}
    let mut hulls=BTreeMap::new();
    for m in &d.modes {
        let allowed:Vec<_>=sde.types.iter().filter(|ty|sde.typelists.contains(i64::from(m.hull_list),ty.type_id,ty.group_id,ty.category_id)).map(|ty|ty.type_id).collect();
        ensure!(!allowed.is_empty(),"missing/empty mode hull list {}",m.hull_list);
        required.extend(allowed.iter().copied());
        hulls.insert(m.id,allowed);
    }
    let mut types=BTreeMap::new();
    for id in required {
        let ty=sde.types.get(id).with_context(||format!("missing Abyss type {id}"))?;
        let radius=ty.radius.context("missing physical radius")?;
        ensure!(radius.is_finite()&&radius>=0.0,"invalid radius for {id}");
        for (initial,capacity) in [(ATTR_SHIELD_CHARGE,Some(ATTR_SHIELD_CAPACITY)),(ATTR_ARMOR_DAMAGE,Some(ATTR_ARMOR_HP)),(ATTR_HULL_DAMAGE,sde.dogma.attributes_by_name("hp").next().map(|a|a.attribute_id))] {
            if let Some(value)=ty.attribute(initial) {
                let cap=capacity.and_then(|a|ty.attribute(a)).context("initial condition without capacity")?;
                ensure!(value.is_finite()&&cap.is_finite()&&value>=0.0&&value<=cap,"invalid initial condition for {id}");
            }
        }
        let attributes:Vec<_>=sde.types.attributes(id).collect();
        ensure!(attributes.iter().all(|(_,v)|v.is_finite()),"nonfinite dogma on {id}");
        types.insert(id,TypeProjection {type_id:id,name:ty.name.clone().unwrap_or_default(),radius,initial_shield:ty.attribute(ATTR_SHIELD_CHARGE),initial_armor_damage:ty.attribute(ATTR_ARMOR_DAMAGE),initial_hull_damage:ty.attribute(ATTR_HULL_DAMAGE),attributes,effects:ty.effects().iter().map(|e|e.effect_id).collect()});
    }
    Ok(CompiledAbyssContent {definitions:d,types,filaments,hulls,admission_cells:0,room_slots:0})
}
fn validate_complete(c:&mut CompiledAbyssContent)->anyhow::Result<()> {
    let d=&c.definitions;
    let mut cells=0;
    let mut rooms=0;
    for mode in 0..d.modes.len() {for tier in 0..d.budgets.len() {
        for ordinal in 0..d.room_extra.len() {
            for layout in &d.layouts {geometry::validate_layout(c,layout,tier,mode,ordinal)?;}
        }
        for weather in &d.environment.weather_ids {
            ensure!(c.filament(tier as i64,*weather).is_some(),"incomplete filament grid");
            rooms+=d.room_extra.len() as i64;
            cells+=1;
        }
    }}
    c.admission_cells=cells;
    c.room_slots=rooms;
    Ok(())
}

fn validate_environment(environment:&EnvironmentPolicy,sde:&Sde)->anyhow::Result<()> {
    for id in environment.weather_types.iter().flatten().chain(environment.cloud_types.iter().flatten()).copied().chain(environment.pylons.iter().flatten().copied()) {
        let ty=sde.types.get(id).with_context(||format!("missing environment type {id}"))?;
        ensure!(!ty.effects().is_empty()&&ty.effects().iter().all(|e|sde.dogma.effect(e.effect_id).is_some()),"missing environment effect for {id}");
        let mut collections=0;
        for (selector,operand) in ATTR_WARFARE_BUFF_IDS.into_iter().zip(ATTR_WARFARE_BUFF_VALUES) {
            let Some(collection)=ty.attribute(selector).filter(|v|*v!=0.0) else {continue};
            ensure!(collection.is_finite()&&collection>0.0&&collection.fract()==0.0&&collection<=f64::from(i32::MAX),"invalid environment collection for {id}");
            ensure!(sde.dbuffs.get(collection as i32).is_some(),"missing environment collection {collection} for {id}");
            ensure!(ty.attribute(operand).is_some_and(|value|value.is_finite()),"missing environment operand for {id}");
            collections+=1;
        }
        ensure!(collections>0,"environment source {id} has no DBuff collections");
    }
    Ok(())
}
