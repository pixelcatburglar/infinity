//! Durable reinforcement, node deployment and campaign settlement.
//! Mirrors entosisCommandNode campaign sources using game.sov_campaigns and
//! real game.items. Calendar jobs create nodes but never advance capture scores.
use infinity_core::consts::sovereignty::ATTACKING_TEAM;
use infinity_storage::{Executor, dao::sovereignty::{campaigns as dao, capture, nodes, structures, systems, windows}};
use infinity_service::call::{db_err, CallError};
use crate::{db::outbox::{dispatch_world, Outbox}, lua, scheduler};
use super::{Resources, NodePublication, CommittedPublication, HubPublication, CaptureObservation, lifecycle::CaptureOutcome};
pub(crate) mod spawning;
mod settlement;
mod clock;
pub use clock::registration;
pub(crate) use clock::advance;

pub(crate) async fn in_system(ex:&(impl Executor+?Sized),system:i64)->Result<Vec<NodePublication>,CallError> {
    let mut result=Vec::new();
    for node in nodes::in_system(ex,system).await.map_err(db_err)? {
        let campaign=dao::read(ex,node.campaign_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
        if campaign.state!=1 {continue;}
        let capture=capture::read(ex,node.item_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
        result.push(NodePublication {node,campaign,capture});
    }
    Ok(result)
}

pub(crate) async fn reinforce(resources:Resources,observation:CaptureObservation)->Result<CaptureOutcome,CallError> {
    reinforce_at(resources, observation, infinity_core::time::filetime_now()).await
}

pub(crate) async fn reinforce_at(resources:Resources,observation:CaptureObservation,now:i64)->Result<CaptureOutcome,CallError> {
    let pin=lua::content_policy("sovereignty")?;
    let rules=pin.campaign()?;
    let hub=structures::snapshots(&resources.db,Some(observation.target.system_id),None).await.map_err(db_err)?.into_iter().next().ok_or_else(super::stale_error)?;
    let defender=hub.system.alliance_id.ok_or_else(super::stale_error)?;
    let windows=windows::read(&resources.db,hub.system.system_id,hub.system.ownership_epoch,now).await.map_err(db_err)?;
    let window=windows.iter().find(|w|w.state!=2 && (w.state==1 || (w.starts_at<=now && now<w.ends_at)));
    let Some(window)=window else {
        let persisted=capture::read(&resources.db,hub.structure.item_id).await.map_err(db_err)?;
        return Ok(CaptureOutcome::Rejected {current:HubPublication {system:hub.system.clone(),hub:Some(hub),capture:persisted},changes:Vec::new()});
    };
    let day=infinity_core::time::filetime_day_start(now+rules.reinforcement_ticks);
    let (start,end)=pin.window(day+window.prime_hour*infinity_core::consts::FILETIME_HOUR,window.adm)?;
    let seed=rand::random::<i64>();
    let starts_at=pin.campaign_start(start,end,spawning::entropy(seed,0))?;
    let constellation=resources.sde.map.system(hub.system.system_id).and_then(|s|s.constellation_id).ok_or_else(super::stale_error)?;
    let row=dao::CampaignRow {campaign_id:0,source_item_id:hub.structure.item_id,source_system_id:hub.system.system_id,constellation_id:constellation,corporation_id:hub.owner_id,defender_id:defender,ownership_epoch:hub.system.ownership_epoch,source_revision:hub.system.revision,event_type:resources.sde.sovereignty.hub().campaign_event_type,starts_at,adm:window.adm,defender_score:rules.initial_defender_score,state:0,revision:0,seed,next_spawn_at:starts_at,next_ordinal:0,target_nodes:rules.initial_nodes,resolved_at:None,content_namespace:pin.namespace().into(),content_version:pin.version().into()};
    let admission=lua::admit_content(&pin)?;
    let frozen=std::sync::Arc::new((observation,hub,row,admission));
    let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let frozen=frozen.clone();
        Box::pin(async move {
            let (observation,hub,row,_admission)=&*frozen;
            let results=super::capture::validate_in(tx,std::slice::from_ref(observation)).await?;
            match results.into_iter().next() {
                Some(super::capture::CheckpointOutcome::Rejected {current,changes})=>return Ok(CaptureOutcome::Rejected {current,changes}),
                Some(super::capture::CheckpointOutcome::NodeRejected {node,changes})=>return Ok(CaptureOutcome::NodeRejected {node,changes}),
                Some(super::capture::CheckpointOutcome::Accepted(_))=>{},
                None=>return Err(super::stale_error()),
            }
            let system=systems::read(tx,row.source_system_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
            let current=capture::read(tx,row.source_item_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
            let target=&observation.target;
            let winner=target.scoring_team;
            let valid=target.score==1.0 && winner==Some(ATTACKING_TEAM) && target.controlling_team==winner && target.rate>0.0 && !target.blocked
                && observation.claimant.as_ref().is_some_and(|c|c.alliance_id!=row.defender_id && observation.contributors.iter().any(|p|p.contributor==*c && p.through==target.score_sim_time));
            let claimant_valid=if let Some(c)=&observation.claimant {
                let location=infinity_storage::dao::characters::ship::current(tx,c.character_id).await.map_err(db_err)?;
                let versions=infinity_storage::dao::sovereignty::sources::versions(tx,&[c.character_id]).await.map_err(db_err)?;
                location.as_ref().is_some_and(|l|super::lifecycle::claimant_location_matches(l,c,row.source_system_id))
                    && versions.first().is_some_and(|v|v.revision==c.source_revision)
            } else {false};
            if system!=hub.system || !valid || !claimant_valid || dao::for_hub(tx,row.source_item_id).await.map_err(db_err)?.is_some() {
                return Ok(CaptureOutcome::Rejected {current:HubPublication {system,hub:Some(hub.clone()),capture:Some(current)},changes:Vec::new()});
            }
            let campaign=dao::insert(tx,row).await.map_err(db_err)?;
            let mut anchor=target.clone();
            anchor.rate=0.0;anchor.scoring_team=None;anchor.blocked=false;
            if !capture::checkpoint(tx,current.revision,&anchor).await.map_err(db_err)? {return Err(super::stale_error());}
            anchor.revision+=1;
            windows::engagement(tx,system.system_id,system.ownership_epoch,now,true).await.map_err(db_err)?;
            clock::schedule(tx,&campaign).await?;
            super::notifications::reinforced(tx,outbox,&campaign).await?;
            outbox.sovereignty(CommittedPublication {campaigns:vec![campaign],hubs:vec![HubPublication {system,hub:Some(hub.clone()),capture:Some(anchor)}],..Default::default()});
            Ok(CaptureOutcome::Claimed)
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}

pub(crate) async fn settle(resources:Resources,observation:CaptureObservation)->Result<CaptureOutcome,CallError> {
    settlement::settle(resources,observation).await
}

/// Source system is already locked by the owning lifecycle transaction.
/// Cancel the job and remove every node without loading any actor.
pub(crate) async fn cancel<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,hub:i64,now:i64)->Result<(),CallError> {
    let Some(row)=dao::for_hub(ex,hub).await.map_err(db_err)? else {return Ok(());};
    let Some(row)=dao::lock(ex,row.campaign_id).await.map_err(db_err)? else {return Err(super::stale_error());};
    clear(ex,outbox,&row).await?;
    let mut after=row.clone();after.state=4;after.resolved_at=Some(now);
    if !dao::update(ex,&row,&after).await.map_err(db_err)? {return Err(super::stale_error());}
    after.revision+=1;
    outbox.sovereignty(CommittedPublication {campaigns:vec![after],..Default::default()});
    Ok(())
}
pub(super) async fn clear<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,row:&dao::CampaignRow)->Result<(),CallError> {
    let mut removed=Vec::new();
    for node in nodes::list(ex,Some(row.campaign_id),None).await.map_err(db_err)? {
        if !nodes::remove(ex,&node).await.map_err(db_err)? {return Err(super::stale_error());}
        removed.push((node.system_id,node.item_id));
    }
    scheduler::cancel(ex,&clock::id(row.campaign_id)).await.map_err(db_err)?;
    outbox.sovereignty(CommittedPublication {removed_nodes:removed,..Default::default()});
    Ok(())
}

/// Restart invalidates online authorization and rebases score clocks, not score values.
pub(crate) async fn recover_locked<X:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<X>,row:&dao::CampaignRow,now:i64)->Result<(),CallError> {
    let system=systems::read(ex,row.source_system_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
    let row=dao::lock(ex,row.campaign_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
    if system.hub_item_id!=Some(row.source_item_id) || system.ownership_epoch!=row.ownership_epoch || system.alliance_id!=Some(row.defender_id) {
        return cancel(ex,outbox,row.source_item_id,now).await;
    }
    let mut publications=Vec::new();
    for node in nodes::list(ex,Some(row.campaign_id),None).await.map_err(db_err)? {
        let mut target=capture::lock(ex,node.item_id).await.map_err(db_err)?.ok_or_else(super::stale_error)?;
        let revision=target.revision;
        if target.ownership_epoch!=row.ownership_epoch || target.defender_team!=row.defender_id || target.system_id!=node.system_id
            || target.content_namespace!=row.content_namespace || target.content_version!=row.content_version {return Err(super::stale_error());}
        target.scoring_team=None;target.rate=0.0;target.blocked=false;target.score_sim_time=now;target.checkpoint_wall_time=now;
        if !capture::checkpoint(ex,revision,&target).await.map_err(db_err)? {return Err(super::stale_error());}
        target.revision+=1;
        publications.push(NodePublication {node,campaign:row.clone(),capture:target});
    }
    clock::schedule(ex,&row).await?;
    outbox.sovereignty(CommittedPublication {nodes:publications,campaigns:vec![row],..Default::default()});
    Ok(())
}
