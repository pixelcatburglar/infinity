//! Startup collision proofs and baked authored room coordinates.
//! No client-private obstacle geometry is claimed. All physical type radii come
//! from the retained SDE projection; effect ranges are not collision radii.
use anyhow::{ensure, Context};
use infinity_core::vector::V3;
use super::model::*;
use crate::space::{add, dist, len};

pub(super) fn rotate(p:V3, layout:&Layout)->V3 {
    let (sin,cos)=layout.rotation_degrees.to_radians().sin_cos();
    [p[0]*cos-p[1]*sin,p[0]*sin+p[1]*cos,p[2]]
}
fn root_position(content:&CompiledAbyssContent,layout:&Layout,slot:usize,count:usize)->V3 {
    let d=&content.definitions;
    let angle=std::f64::consts::TAU*slot as f64/count as f64;
    rotate(add(d.geometry.npc_center,[angle.cos()*layout.npc_radius,angle.sin()*layout.npc_radius,d.geometry.npc_z[slot%d.geometry.npc_z.len()]]),layout)
}
pub(super) fn place_npcs(content:&CompiledAbyssContent,layout:&Layout,room:&mut RoomPlan,tier:i64)->anyhow::Result<()> {
    let count=room.npcs.len();
    let d=&content.definitions;
    let family=d.families.iter().find(|f|f.id==room.family_id).context("missing planned NPC family")?;
    for slot in 0..count {
        room.npcs[slot].position=root_position(content,layout,slot,count);
        let controller=family.leaders.iter().chain(&family.pool).any(|c|c.type_id==room.npcs[slot].type_id&&c.controller);
        if !controller { continue; }
        for offset in d.child_offsets.iter().take(d.children_by_tier[tier as usize] as usize) {
            room.npcs.push(NpcPlan {type_id:d.child_type,position:add(room.npcs[slot].position,rotate(*offset,layout)),required:false,controller_slot:Some(slot as i64),cost:0,behavior:room.npcs[slot].behavior.clone(),tags:Vec::new(),weight:0});
        }
    }
    Ok(())
}
fn radius(content:&CompiledAbyssContent,id:i32)->anyhow::Result<f64> {
    Ok(content.types.get(&id).with_context(||format!("missing retained radius {id}"))?.radius)
}
fn validate_spheres(spheres:&[(V3,f64)], safe:f64)->anyhow::Result<()> {
    for (index,(p,r)) in spheres.iter().enumerate() {
        ensure!(p.iter().all(|v|v.is_finite())&&r.is_finite()&&*r>=0.0,"invalid collision sphere");
        ensure!(len(*p)+r<=safe,"object {index} outside safe boundary");
        for (other,(q,s)) in spheres[..index].iter().enumerate() {
            ensure!(dist(*p,*q)>r+s,"collision between slots {other} and {index}: distance {}, required {}",dist(*p,*q),r+s);
        }
    }
    Ok(())
}
pub(super) fn validate_room(content:&CompiledAbyssContent,room:&RoomPlan)->anyhow::Result<()> {
    let mut spheres:Vec<_>=room.npcs.iter().map(|n|Ok((n.position,radius(content,n.type_id)?))).collect::<anyhow::Result<_>>()?;
    for object in &room.objects {
        // Weather is a nonphysical room-wide DBuff producer, not a destiny obstacle.
        if object.kind!=ObjectKind::Weather { spheres.push((object.position,radius(content,object.type_id)?)); }
    }
    validate_spheres(&spheres,content.definitions.boundary.safe_radius)
}

/// Prove every possible roster cardinality and choice, not just one lucky draw.
/// A controller's envelope includes all child offsets and the real child radius;
/// treating every root as a possible controller is deliberately conservative.
pub(super) fn validate_layout(content:&CompiledAbyssContent,layout:&Layout,tier:usize,mode:usize,ordinal:usize)->anyhow::Result<()> {
    let d=&content.definitions;
    let e=&d.environment;
    let budget=d.budgets[tier]+d.room_extra[ordinal];
    let candidates:Vec<_>=d.families.iter().filter(|f|super::generator::family_eligible(f,tier as i64,budget)).flat_map(|f|f.leaders.iter().chain(&f.pool)).filter(|c|c.minimum_tier<=tier as i64&&c.cost<=budget).collect();
    let mut root_radius=0.0_f64;
    for c in &candidates { root_radius=root_radius.max(radius(content,c.type_id)?); }
    if candidates.iter().any(|c|c.controller) {
        for offset in d.child_offsets.iter().take(d.children_by_tier[tier] as usize) { root_radius=root_radius.max(len(*offset)+radius(content,d.child_type)?); }
    }
    let mut fixed=vec![(rotate(d.geometry.exit,layout),radius(content,if ordinal+1==d.room_extra.len(){e.final_gate}else{e.internal_gate})?),
        (rotate(d.geometry.cache,layout),radius(content,e.cache_by_mode[mode])?)];
    for p in &d.geometry.extraction { fixed.push((rotate(*p,layout),radius(content,e.extraction_type)?)); }
    for slot in 0..2 {
        let cloud_radius=e.cloud_types.iter().map(|family|radius(content,family[e.size_by_tier[tier]])).collect::<anyhow::Result<Vec<_>>>()?.into_iter().fold(0.0_f64,f64::max);
        fixed.push((rotate(d.geometry.environment[slot],layout),cloud_radius));
    }
    for (slot,id) in [(2,e.pylons[tier]),(3,e.suppressors[tier])] { if let Some(id)=id {fixed.push((rotate(d.geometry.environment[slot],layout),radius(content,id)?));} }
    let hull_radius=content.hulls.get(&d.modes[mode].id).context("missing mode hulls")?.iter().map(|id|radius(content,*id)).collect::<anyhow::Result<Vec<_>>>()?.into_iter().fold(0.0_f64,f64::max);
    fixed.push((rotate(d.geometry.arrival,layout),hull_radius));
    let fixed_count=fixed.len();
    fixed.reserve(d.max_roots as usize);
    for count in 1..=d.max_roots as usize {
        fixed.truncate(fixed_count);
        for slot in 0..count {fixed.push((root_position(content,layout,slot,count),root_radius));}
        validate_spheres(&fixed,d.boundary.safe_radius).with_context(||format!("layout {} tier {tier} mode {} room {} count {count}",layout.id,d.modes[mode].id,ordinal+1))?;
    }
    // Same-controller child pairs cannot be represented by an envelope proof.
    let child_radius=radius(content,d.child_type)?;
    let controller_radius=candidates.iter().filter(|c|c.controller).map(|c|radius(content,c.type_id)).collect::<anyhow::Result<Vec<_>>>()?.into_iter().fold(0.0_f64,f64::max);
    for (i,p) in d.child_offsets.iter().take(d.children_by_tier[tier] as usize).enumerate() {
        ensure!(len(*p)>controller_radius+child_radius,"controller-child collision");
        for q in &d.child_offsets[..i] {ensure!(dist(*p,*q)>child_radius+child_radius,"child-child collision");}
    }
    Ok(())
}
