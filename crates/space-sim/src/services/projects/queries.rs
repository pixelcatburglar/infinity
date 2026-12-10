//! Scoped project snapshots, bounded history and contributor summaries.
//! Uses persisted drafts/pools/rights, never newest-policy repricing or private delta replay.
use infinity_storage::{Executor,dao::projects::{self,ProjectRow,instances::{Scope,Cursor}}};
use infinity_service::{identity::Identity,corporation};
use crate::gateway::corporation_projects::model::{GoalSnapshot,Payment,ContributorSummary,Earning,Page,GoalId};
use super::{Error,Resources,model};

/// Public goal.proto State enum values consumed by the original goal model.
const STATE_ACTIVE:i32=1;
const STATE_CLOSED:i32=2;
const STATE_COMPLETED:i32=3;
const STATE_EXPIRED:i32=4;

pub(crate) async fn snapshot(ex:&(impl Executor+?Sized),row:&ProjectRow)->Result<GoalSnapshot,Error>{
    let draft=model::draft(row)?;
    let mut payments=Vec::new();
    for pool in projects::pools::for_project(ex,&row.id).await?{
        let config=draft.reward_pools.get(usize::try_from(pool.pool_index).map_err(|_|Error::Invalid)?).ok_or(Error::Invalid)?;
        payments.push(Payment{asset:model::uuid(&pool.asset_id)?,period:config.period,benefactor:row.corporation_id,original:row.target,remaining:row.target-row.progress,unit:model::currency(pool.rate_nanos)?});
    }
    let state=match row.status.as_str(){"active"=>STATE_ACTIVE,"closed"=>STATE_CLOSED,"completed"=>STATE_COMPLETED,"expired"=>STATE_EXPIRED,_=>return Err(Error::NotFound)};
    Ok(GoalSnapshot{id:model::uuid(&row.id)?,draft,creator:row.creator_id,corporation:row.corporation_id,created:model::timestamp(row.created_at),finished:row.finished_at.map(model::timestamp),state,current:row.progress,payments,annotations:Default::default()})
}
pub(crate) async fn authorized(resources:&Resources,identity:&Identity,id:&str)->Result<ProjectRow,Error>{
    let row=projects::instances::get(&resources.db,id).await?.filter(|r|r.status!="deleted"&&r.namespace==super::NAMESPACE).ok_or(Error::NotFound)?;
    let current=corporation::load(&resources.db,identity.char_id).await?.is_some_and(|a|a.live&&a.corporation==row.corporation_id);
    if !current&&!projects::participants::get(&resources.db,id,identity.char_id).await?.is_some_and(|p|p.progress>0){return Err(Error::NotFound)}
    resources.policies.resolve(&row.namespace,&row.version)?;
    Ok(row)
}
pub(crate) async fn get(resources:&Resources,identity:&Identity,id:&str)->Result<GoalSnapshot,Error>{
    let row=authorized(resources,identity,id).await?;snapshot(&resources.db,&row).await
}
pub(crate) async fn capacity(resources:&Resources,identity:&Identity)->Result<(u32,u32),Error>{
    let a=corporation::load(&resources.db,identity.char_id).await?.filter(|a|a.live&&corporation::is_player_corp(a.corporation)).ok_or(Error::Forbidden)?;
    Ok((u32::try_from(projects::instances::count_active(&resources.db,a.corporation).await?).map_err(|_|Error::Invalid)?,resources.config.capacity))
}
#[derive(serde::Serialize,serde::Deserialize)]
struct PageToken{scope:String,character:i64,corporation:i64,last:Cursor}
fn page_size(page:&Page)->Result<i64,Error>{if page.size==0||page.size>model::MAX_PAGE{return Err(Error::Invalid)}Ok(i64::from(page.size))}
fn encode<T:serde::Serialize>(value:&T)->Result<String,Error>{serde_json::to_string(value).map_err(|e|anyhow::Error::from(e).into())}
fn decode<T:serde::de::DeserializeOwned>(token:&str)->Result<T,Error>{serde_json::from_str(token).map_err(|_|Error::Invalid)}
pub(crate) async fn page(resources:&Resources,identity:&Identity,request:&Page,scope:Scope)->Result<(Vec<GoalId>,String),Error>{
    let size=page_size(request)?;
    let a=corporation::load(&resources.db,identity.char_id).await?.filter(|a|a.live).ok_or(Error::Forbidden)?;
    let tag=match scope{Scope::Active=>"active".to_owned(),Scope::Inactive{start,end}=>format!("inactive:{start}:{end}"),Scope::Mine{..}=>"mine".to_owned()};
    if !matches!(scope,Scope::Mine{..})&&!corporation::is_player_corp(a.corporation){return Err(Error::Forbidden)}
    let token=if request.token.is_empty(){None}else{let t:PageToken=decode(&request.token)?;if t.scope!=tag||t.character!=identity.char_id||t.corporation!=a.corporation{return Err(Error::Invalid)}model::uuid(&t.last.id)?;Some(t)};
    let mut rows=projects::instances::page(&resources.db,a.corporation,scope,token.as_ref().map(|t|&t.last),size+1).await?;
    let more=rows.len()>size as usize;if more{rows.pop();}
    let next=if more{let row=rows.last().ok_or(Error::Invalid)?;encode(&PageToken{scope:tag,character:identity.char_id,corporation:a.corporation,last:Cursor{created_at:row.created_at,id:row.id.clone()}})?}else{String::new()};
    let mut ids=Vec::with_capacity(rows.len());for row in rows{resources.policies.resolve(&row.namespace,&row.version)?;ids.push(model::uuid(&row.id)?);}
    Ok((ids,next))
}
async fn summary_row(ex:&(impl Executor+?Sized),row:&ProjectRow,character:i64,progress:u64)->Result<ContributorSummary,Error>{
    let mut earnings=Vec::new();
    for entitlement in projects::participants::entitlements(ex,&row.id,character).await?{earnings.push(Earning{total:progress,redeemed:entitlement.redeemed_units});}
    Ok(ContributorSummary{goal:model::uuid(&row.id)?,contributor:character,progress,earnings})
}
pub(crate) async fn my_summary(resources:&Resources,identity:&Identity,id:&str)->Result<ContributorSummary,Error>{
    let row=authorized(resources,identity,id).await?;
    let participant=projects::participants::get(&resources.db,id,identity.char_id).await?.filter(|p|p.progress>0).ok_or(Error::NotFound)?;
    summary_row(&resources.db,&row,identity.char_id,participant.progress).await
}
#[derive(serde::Serialize,serde::Deserialize)]
struct ContributorToken{goal:String,actor:i64,last:i64}
pub(crate) async fn contributors(resources:&Resources,identity:&Identity,id:&str,request:&Page)->Result<(Vec<ContributorSummary>,String),Error>{
    let size=page_size(request)?;let row=authorized(resources,identity,id).await?;
    model::authority(&resources.db,identity.char_id,row.corporation_id).await?;
    let after=if request.token.is_empty(){None}else{let token:ContributorToken=decode(&request.token)?;if token.goal!=id||token.actor!=identity.char_id{return Err(Error::Invalid)}Some(token.last)};
    let mut participants=projects::participants::list(&resources.db,id,after,size+1).await?;
    let more=participants.len()>size as usize;if more{participants.pop();}
    let next=if more{encode(&ContributorToken{goal:id.to_owned(),actor:identity.char_id,last:participants.last().ok_or(Error::Invalid)?.character_id})?}else{String::new()};
    let mut summaries=Vec::with_capacity(participants.len());for p in participants{summaries.push(summary_row(&resources.db,&row,p.character_id,p.progress).await?);}
    Ok((summaries,next))
}
