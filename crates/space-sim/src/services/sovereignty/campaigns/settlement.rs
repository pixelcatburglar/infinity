//! Serialized node completion and atomic defender/attacker outcomes.
//! Captures bind the real item, source claim epoch and retained policy; no offline endpoints.
use infinity_core::consts::sovereignty::ATTACKING_TEAM;
use std::sync::Arc;
use infinity_storage::dao::sovereignty::{campaigns as dao,capture,nodes,policy as policy_dao,structures,systems,windows};
use infinity_service::call::{db_err,CallError};
use crate::{db::outbox::{dispatch_world,Outbox},lua};
use super::super::{Resources,CaptureObservation,NodePublication,CommittedPublication,HubPublication,CapitalPublication,lifecycle::{self,CaptureOutcome},policy};

pub(super) async fn settle(resources:Resources,observation:CaptureObservation)->Result<CaptureOutcome,CallError> {
    let now=infinity_core::time::filetime_now();
    let Some(node)=nodes::read(&resources.db,observation.target.target_item_id).await.map_err(db_err)? else {return Ok(CaptureOutcome::NodeRejected {node:None,changes:Vec::new()});};
    let expected=dao::read(&resources.db,node.campaign_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
    let pin=lua::retained_content(&expected.content_namespace,&expected.content_version)?;
    let rules=pin.campaign()?;
    let mut remaining=nodes::list(&resources.db,Some(expected.campaign_id),None).await.map_err(db_err)?;
    let original=remaining.clone();remaining.retain(|n|n.item_id!=node.item_id);
    let spawns=super::spawning::prepare(&resources,&pin,&expected,&remaining,(expected.target_nodes-remaining.len() as i64).max(0),false)?;
    let hub=structures::snapshots(&resources.db,Some(expected.source_system_id),None).await.map_err(db_err)?.into_iter().next().ok_or_else(super::super::stale_error)?;
    let expected_policy=policy_dao::read(&resources.db,expected.defender_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
    let owned=systems::for_alliance(&resources.db,expected.defender_id).await.map_err(db_err)?;
    let current_pin=lua::content_policy("sovereignty")?;
    let loss=policy::prepare_loss(&current_pin,&expected_policy,&owned,expected.source_system_id,now)?;
    let delta=rules.score_per_node;
    let skyhook_boundary=Arc::new(crate::services::skyhooks::transitions::prepare(&resources.db,expected.source_system_id).await?);
    let admission=lua::admit_content(&current_pin)?;
    let frozen=Arc::new((observation,node,expected,original,spawns,hub,expected_policy,owned,loss,admission,resources.clone()));
    let world=resources.world.clone();
    let upgrade_drop=crate::services::sov_upgrades::transitions::prepare_drop()?;
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let frozen=frozen.clone();
        let skyhook_boundary=Arc::clone(&skyhook_boundary);
        Box::pin(async move {
            let (observation,node,expected,original,spawns,hub,expected_policy,owned,loss,_admission,resources)=&*frozen;
            let mut alliances:Vec<_>=observation.contributors.iter().map(|p|p.contributor.alliance_id).chain(std::iter::once(expected.defender_id)).collect();alliances.sort_unstable();alliances.dedup();
            let mut corps:Vec<_>=observation.contributors.iter().map(|p|p.contributor.corporation_id).chain(std::iter::once(expected.corporation_id)).collect();corps.sort_unstable();corps.dedup();
            let mut characters:Vec<_>=observation.contributors.iter().map(|p|p.contributor.character_id).collect();characters.sort_unstable();characters.dedup();
            if !skyhook_boundary.admit(tx,&alliances,&corps,&characters).await? {return Err(super::super::stale_error());}
            let locked_policy=policy_dao::lock(tx,expected.defender_id).await.map_err(db_err)?;
            let workforce=skyhook_boundary.prelock(tx).await?;
            let system=systems::lock(tx,expected.source_system_id).await.map_err(db_err)?;
            let Some(actual)=dao::lock(tx,expected.campaign_id).await.map_err(db_err)? else {return Err(super::super::stale_error());};
            if actual.state!=1 {return Ok(CaptureOutcome::NodeRejected {node:None,changes:Vec::new()});}
            if actual!=*expected || nodes::list(tx,Some(actual.campaign_id),None).await.map_err(db_err)?!=*original || locked_policy!=*expected_policy || systems::for_alliance(tx,actual.defender_id).await.map_err(db_err)?!=*owned {return Err(super::super::stale_error());}
            let Some(current_node)=nodes::lock(tx,node.item_id).await.map_err(db_err)? else {return Ok(CaptureOutcome::NodeRejected {node:None,changes:Vec::new()});};
            let anchor=capture::lock(tx,node.item_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
            let validation=super::super::authority::validate_contributors(tx,&observation.contributors,observation.target.score_sim_time).await?;
            let target=&observation.target;
            let winner=target.scoring_team.filter(|t|Some(*t)==target.controlling_team);
            let passive=observation.contributors.is_empty() && winner==Some(actual.defender_id) && target.rate==anchor.defensive_regen_rate/actual.adm;
            let claimant=observation.claimant.as_ref();
            let active=claimant.is_some_and(|c|observation.contributors.iter().any(|p|p.contributor==*c && p.through==target.score_sim_time)
                && winner==Some(if c.alliance_id==actual.defender_id {actual.defender_id}else {ATTACKING_TEAM}));
            let current_claimant=if let Some(c)=claimant {
                let location=infinity_storage::dao::characters::ship::current(tx,c.character_id).await.map_err(db_err)?;
                let versions=infinity_storage::dao::sovereignty::sources::versions(tx,&[c.character_id]).await.map_err(db_err)?;
                location.as_ref().is_some_and(|l|lifecycle::claimant_location_matches(l,c,node.system_id)) && versions.first().is_some_and(|v|v.revision==c.source_revision)
            } else {passive};
            if current_node!=*node || system!=hub.system || system.hub_item_id!=Some(actual.source_item_id) || system.ownership_epoch!=actual.ownership_epoch || system.revision!=observation.system_revision
                || target.ownership_epoch!=actual.ownership_epoch || target.system_id!=node.system_id || target.revision!=anchor.revision
                || target.content_namespace!=anchor.content_namespace || target.content_version!=anchor.content_version
                || target.capture_time_seconds!=anchor.capture_time_seconds || target.defensive_regen_rate!=anchor.defensive_regen_rate
                || !validation.valid || !current_claimant || target.score!=1.0 || !target.rate.is_finite() || target.rate<=0.0 || target.blocked || !(passive || active) {
                return Ok(CaptureOutcome::NodeRejected {node:Some(NodePublication {node:current_node,campaign:actual,capture:anchor}),changes:validation.changes});
            }
            if !nodes::remove(tx,node).await.map_err(db_err)? {return Err(super::super::stale_error());}
            outbox.sovereignty(CommittedPublication {removed_nodes:vec![(node.system_id,node.item_id)],..Default::default()});
            let mut after=actual.clone();
            after.defender_score=(after.defender_score+if winner==Some(actual.defender_id) {delta}else {-delta}).clamp(0,100);
            if after.defender_score==0 || after.defender_score==100 {
                after.state=if after.defender_score==0 {3}else {2};after.resolved_at=Some(now);
                super::clear(tx,outbox,&actual).await?;
                if after.state==3 {
                    crate::services::skyhooks::transitions::apply(tx,outbox,&skyhook_boundary,now).await?;
                    let target=capture::read(tx,actual.source_item_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
                    crate::services::sov_upgrades::transitions::destroy(tx,outbox,&resources.world,hub,now,upgrade_drop).await?;
                    let (updated,history)=lifecycle::destroy_locked(tx,hub,&target,super::super::TransitionKind::CampaignDestroyed,now,None,&actual.content_namespace,&actual.content_version,&format!("campaign:{}",actual.campaign_id)).await?;
                    let capital=policy::apply(tx,expected_policy,loss,now).await?;
                    skyhook_boundary.reconcile(tx,outbox,workforce,&resources.sde).await?;
                    super::super::notifications::transition(tx,outbox,&super::super::notifications::HubTransition {history,before:Some(hub.clone()),after:None,capital:(capital!=*expected_policy).then(||(expected_policy.clone(),capital.clone())),destruct_deadline:None}).await?;
                    outbox.sovereignty(CommittedPublication {hubs:vec![HubPublication {system:updated,hub:None,capture:None}],capitals:vec![CapitalPublication::new(capital,expected_policy)],..Default::default()});
                } else {
                    let mut anchor=capture::lock(tx,actual.source_item_id).await.map_err(db_err)?.ok_or_else(super::super::stale_error)?;
                    let revision=anchor.revision;anchor.controlling_team=Some(actual.defender_id);anchor.scoring_team=None;anchor.score=1.0;anchor.rate=0.0;anchor.blocked=false;anchor.score_sim_time=now;anchor.checkpoint_wall_time=now;
                    if !capture::checkpoint(tx,revision,&anchor).await.map_err(db_err)? {return Err(super::super::stale_error());}anchor.revision+=1;
                    windows::engagement(tx,actual.source_system_id,actual.ownership_epoch,now,true).await.map_err(db_err)?;
                    windows::secure_until_next_day(tx,actual.source_system_id,actual.ownership_epoch,now).await.map_err(db_err)?;
                    let windows=windows::read(tx,actual.source_system_id,actual.ownership_epoch,now).await.map_err(db_err)?;
                    outbox.sovereignty(CommittedPublication {windows,hubs:vec![HubPublication {system,hub:Some(hub.clone()),capture:Some(anchor)}],..Default::default()});
                }
            } else {
                let mut spawned=super::spawning::apply(tx,&resources,&mut after,spawns,now).await?;
                for publication in &mut spawned {publication.campaign.revision=actual.revision+1;}
                outbox.sovereignty(CommittedPublication {nodes:spawned,..Default::default()});
            }
            if !dao::update(tx,&actual,&after).await.map_err(db_err)? {return Err(super::super::stale_error());}after.revision+=1;
            outbox.sovereignty(CommittedPublication {campaigns:vec![after],..Default::default()});
            Ok(CaptureOutcome::Claimed)
        })
    },|value,outbox|async move {dispatch_world(value,outbox,&world)}).await
}
