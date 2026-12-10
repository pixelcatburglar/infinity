//! Freelance commitment eligibility and retained participation transitions.
//! Mirrors Commit/Kick/Resign using current ACL, birth time and effective skills.
//! Admission restrictions never revoke earned rights or already-committed performance.
use infinity_service::identity::Identity;
use infinity_storage::{Executor,dao::projects::{self,ProjectRow,freelance as store}};
use infinity_core::consts::{FILETIME_DAY,FILETIME_SECOND,FILETIME_UNIX_EPOCH};
use crate::{db::outbox::{self,Outbox},gateway::freelance_projects::model::{Response,Refusal}};
use super::{queries,notices,refused};
use super::super::{Error,Resources};
use super::super::progress::batch::Batch;
use std::sync::Arc;
/// inventorycommon.const.typeFreelancing; effective grants use the shared skill snapshot.
const TYPE_FREELANCING:i32=91017;
pub(crate) async fn performance_in(ex:&(impl Executor+?Sized),project:&ProjectRow,character:i64,at:i64)->Result<store::Participation,Error>{
 if project.status!="active"||project.deadline.is_some_and(|end|at>=end){return Err(Error::Conflict)}
 store::participant(ex,&project.id,character).await?.filter(|p|p.state=="committed").ok_or(Error::Forbidden)
}
pub(crate) async fn commit(resources:&Resources,identity:&Identity,id:&str,at:i64)->Result<Response,Error>{
 loop {
  let row=projects::instances::get(&resources.db,id).await?.filter(|p|p.status!="deleted"&&p.namespace==super::NAMESPACE).ok_or(Error::NotFound)?;
  let extension=store::get(&resources.db,id).await?.ok_or(Error::NotFound)?;
  let pin=resources.policies.resolve(&row.namespace,&row.version)?;
  let capacities=pin.freelance_projects().ok_or(Error::Unavailable)?.skill_capacities;
  let actor=identity.char_id;
  let batch=match Batch::prepare(resources,row.corporation_id).await{Ok(batch)=>Arc::new(batch),Err(Error::Conflict)=>continue,Err(e)=>return Err(e)};
  let _acl=infinity_social::access_groups::lock().await;
  let _market=infinity_economy::market::lock().await;
  let id=id.to_owned();
  let result=resources.db.transaction::<_,_,Error,Outbox,_,_,_>(|tx,outbox|{let id=id.clone();let expected=extension.clone();let batch=Arc::clone(&batch);let resources=resources.clone();Box::pin(async move{
   batch.prelock(tx,std::slice::from_ref(&id),&[actor]).await?;
   let extension=store::get(tx,&id).await?.ok_or(Error::NotFound)?;if extension!=expected{return Err(Error::Conflict)}
   batch.apply(tx,outbox,&resources).await?;
   let current=projects::instances::get(tx,&id).await?.ok_or(Error::NotFound)?;
   let at=infinity_core::time::filetime_now().max(at);
   if current.status!="active"||current.deadline.is_some_and(|end|at>=end){return Ok(refused(Refusal::InvalidProjectState))}
   if store::participant(tx,&id,actor).await?.is_some_and(|p|p.state!="resigned"){return Ok(refused(Refusal::InvalidParticipationState))}
   if !queries::acl_allows(tx,actor,&extension).await?{return Ok(refused(Refusal::Restricted))}
   let born=infinity_storage::dao::characters::social::public_info(tx,actor,FILETIME_SECOND,FILETIME_UNIX_EPOCH).await?.ok_or(Error::Forbidden)?.created;
   let age=at.checked_sub(born).filter(|age|*age>=0).ok_or(Error::Invalid)?/FILETIME_DAY;
   if extension.minimum_age.is_some_and(|min|age<min)||extension.maximum_age.is_some_and(|max|age>max){
    let restriction=queries::draft(&extension)?.restrictions.and_then(|r|r.age).ok_or(Error::Invalid)?;return Ok(refused(Refusal::InvalidCharacterAge(restriction)))
   }
   let skills=infinity_service::skills::snapshot_at(tx,&resources.sde,actor,at).await?;
   let level=usize::try_from(skills.level(TYPE_FREELANCING)).ok().filter(|level|*level<capacities.len()).ok_or(Error::Invalid)?;
   if store::committed_count(tx,actor).await?>=i64::from(capacities[level]){return Ok(refused(Refusal::MaxCommittedProjects))}
   if store::counts(tx,&id).await?.committed>=extension.max_committed{return Ok(refused(Refusal::MaxCommittedParticipants))}
   if !store::commit(tx,&id,actor,at).await?{return Err(Error::Conflict)}
   notices::added(tx,outbox,&current).await?;Ok(Response::Empty)
  })},|result,outbox|std::future::ready(outbox::dispatch_world(result,outbox,&resources.world).map_err(Error::from))).await;
  match result{Err(Error::Conflict)=>continue,other=>return other}
 }
}
pub(crate) async fn leave(resources:&Resources,identity:&Identity,id:&str,participant:Option<i64>,at:i64)->Result<Response,Error>{
 loop {
  let(row,_)=queries::authorized(resources,identity,id).await?;
  let actor=identity.char_id;let target=participant.unwrap_or(actor);
  let batch=match Batch::prepare(resources,row.corporation_id).await{Ok(batch)=>Arc::new(batch),Err(Error::Conflict)=>continue,Err(e)=>return Err(e)};
  let _market=infinity_economy::market::lock().await;
  let id=id.to_owned();
  let result=resources.db.transaction::<_,_,Error,Outbox,_,_,_>(|tx,outbox|{let id=id.clone();let batch=Arc::clone(&batch);let resources=resources.clone();Box::pin(async move{
   let mut characters=vec![actor,target];characters.sort_unstable();characters.dedup();
   batch.prelock(tx,std::slice::from_ref(&id),&characters).await?;
   let at=infinity_core::time::filetime_now().max(at);
   let before=projects::instances::get(tx,&id).await?.ok_or(Error::NotFound)?;
   if participant.is_some()&&!queries::manager(tx,actor,&before).await?{return Ok(refused(Refusal::CannotManageProjects))}
   if before.status!="active"||before.deadline.is_some_and(|end|at>=end){return Ok(refused(Refusal::InvalidProjectState))}
   batch.apply(tx,outbox,&resources).await?;
   let current=projects::instances::get(tx,&id).await?.ok_or(Error::NotFound)?;
   if !store::leave(tx,&id,target,if participant.is_some(){"kicked"}else{"resigned"},at).await?{return Ok(refused(Refusal::InvalidParticipationState))}
   if participant.is_some(){notices::kicked(outbox,&current,target)?;}
   notices::removed(tx,outbox,&current).await?;Ok(Response::Empty)
  })},|result,outbox|std::future::ready(outbox::dispatch_world(result,outbox,&resources.world).map_err(Error::from))).await;
  match result{Err(Error::Conflict)=>continue,other=>return other}
 }
}
