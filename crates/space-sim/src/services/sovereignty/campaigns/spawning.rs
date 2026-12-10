//! Low-frequency pure node plans prepared outside transactions and actor locks.
//! Positions derive from the loaded source constellation and persist on real items.
use infinity_storage::{Executor,dao::sovereignty::{campaigns::CampaignRow,capture::{self,CaptureRow},nodes::{self,NodeRow}}};
use infinity_service::call::{db_err,CallError};
use crate::lua::content::PinnedPolicy;
use super::super::{Resources,NodePublication};

/// SplitMix64 increment and avalanche multipliers (splitmix64.c, Vigna).
const MIX_INCREMENT:u64=0x9e3779b97f4a7c15;
const MIX_FIRST_MULTIPLIER:u64=0xbf58476d1ce4e5b9;
const MIX_SECOND_MULTIPLIER:u64=0x94d049bb133111eb;
/// SplitMix64's ordered xor-shift distances.
const MIX_FIRST_SHIFT:u32=30;
const MIX_SECOND_SHIFT:u32=27;
const MIX_FINAL_SHIFT:u32=31;
/// Retain exactly binary64's 53 significant bits for a uniform value in [0,1).
const UNIFORM_LOW_BITS:u32=u64::BITS-f64::MANTISSA_DIGITS;

/// Stable, replayable entropy from the campaign seed and durable spawn ordinal.
pub(super) fn entropy(seed:i64,ordinal:i64)->f64 {
    let mut value=(seed as u64).wrapping_add(ordinal as u64).wrapping_add(MIX_INCREMENT);
    value=(value^(value>>MIX_FIRST_SHIFT)).wrapping_mul(MIX_FIRST_MULTIPLIER);
    value=(value^(value>>MIX_SECOND_SHIFT)).wrapping_mul(MIX_SECOND_MULTIPLIER);
    ((value^(value>>MIX_FINAL_SHIFT))>>UNIFORM_LOW_BITS) as f64 / ((1u64<<f64::MANTISSA_DIGITS) as f64)
}
#[derive(Clone)]
pub(super) struct Spawn {system:i64,ordinal:i64,position:[f64;3]}

pub(super) fn prepare(resources:&Resources,pin:&PinnedPolicy,row:&CampaignRow,existing:&[NodeRow],count:i64,growth:bool)->Result<Vec<Spawn>,CallError> {
    let mut candidates:Vec<_>=resources.sde.map.systems().filter(|s|s.constellation_id==Some(row.constellation_id)
        && s.faction_id.is_none() && s.security.is_some_and(|v|v.is_finite() && v<=resources.sde.sovereignty.hub().deploy.max_security_level)
        && resources.sde.map.celestials(s.solar_system_id).any(|c|c.group_id==Some(i64::from(infinity_core::consts::GROUP_SUN)) && [c.x,c.y,c.z].iter().all(|v|v.is_some_and(f64::is_finite))))
        .map(|s|(s.solar_system_id,existing.iter().filter(|n|n.system_id==s.solar_system_id).count() as i64)).collect();
    candidates.sort_unstable_by_key(|c|c.0);
    let mut result=Vec::new();
    for offset in 0..count {
        let ordinal=row.next_ordinal+offset;
        let draw=entropy(row.seed,if growth {row.next_spawn_at}else {ordinal});
        let Some(system)=pin.campaign_spawn(&candidates,existing.len() as i64+result.len() as i64,draw,growth)? else {break;};
        let star=resources.sde.map.celestials(system).find(|c|c.group_id==Some(i64::from(infinity_core::consts::GROUP_SUN))).ok_or_else(super::super::stale_error)?;
        let distance=f64::from(resources.sde.celestial_radius(star))
            + resources.sde.sovereignty.hub().deploy.fixed_star_distance_m as f64;
        let angle=entropy(row.seed,ordinal+1)*std::f64::consts::TAU;
        let position=[star.x.ok_or_else(super::super::stale_error)?+distance*angle.cos(),star.y.ok_or_else(super::super::stale_error)?,star.z.ok_or_else(super::super::stale_error)?+distance*angle.sin()];
        result.push(Spawn {system,ordinal,position});
        if let Some(candidate)=candidates.iter_mut().find(|c|c.0==system) {candidate.1+=1;}
    }
    if !growth && result.len() as i64!=count {
        return Err(db_err(anyhow::anyhow!("insufficient legal command-node capacity: required {count}, planned {}",result.len())));
    }
    Ok(result)
}

pub(super) async fn apply(ex:&(impl Executor+?Sized),resources:&Resources,row:&mut CampaignRow,spawns:&[Spawn],now:i64)->Result<Vec<NodePublication>,CallError> {
    let definition=resources.sde.sovereignty.command_node().ok_or_else(||db_err(anyhow::anyhow!("command-node component missing")))?;
    let hub_anchor=capture::read(ex,row.source_item_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
    let mut result=Vec::new();
    for spawn in spawns {
        let node=nodes::create(ex,row.campaign_id,spawn.system,spawn.ordinal,definition.type_id,infinity_core::consts::OWNER_SCC,spawn.position).await.map_err(db_err)?;
        let target=CaptureRow {target_item_id:node.item_id,system_id:node.system_id,ownership_epoch:row.ownership_epoch,controlling_team:Some(row.defender_id),scoring_team:None,defender_team:row.defender_id,score:0.0,rate:0.0,blocked:false,score_sim_time:now,checkpoint_wall_time:now,revision:0,capture_time_seconds:definition.capture.capture_time_seconds,defensive_regen_rate:definition.capture.defensive_regen_rate,checkpoint_interval_ms:hub_anchor.checkpoint_interval_ms,content_namespace:row.content_namespace.clone(),content_version:row.content_version.clone()};
        if !capture::insert(ex,&target).await.map_err(db_err)? {return Err(super::super::stale_error());}
        row.next_ordinal=spawn.ordinal+1;
        result.push(NodePublication {node,campaign:row.clone(),capture:target});
    }
    Ok(result)
}
