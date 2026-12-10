//! Ephemeral freelance notices from committed business state and real audiences.
//! Mirrors freelance project/itemdelivery listeners. Private updates target only
//! their actor; creation targets current owning-corporation managers, not observers.
use infinity_storage::{Executor,dao::projects::{ProjectRow,freelance as store}};
use infinity_wire::protocol::target_group::Target;
use crate::{db::outbox::Outbox,gateway::{freelance_projects::{model::{Access,Notice},encode_notice},notices::{GatewayNotice,producer_error}}};
use super::{queries,super::{Error,model}};
pub(crate) fn private<E>(outbox:&mut Outbox<E>,character:i64,notice:Notice)->Result<(),Error>{
 let recipient=Target::Character(u32::try_from(character).map_err(|_|Error::Invalid)?);
 let payload=encode_notice(&notice).map_err(|e|Error::Internal(producer_error(e)))?;
 outbox.notify_gateway(GatewayNotice::new(recipient,&payload).map_err(|e|Error::Internal(producer_error(e)))?);Ok(())
}
pub(super) async fn managers(ex:&(impl Executor+?Sized),project:&ProjectRow)->Result<Vec<i64>,Error>{Ok(store::manager_ids(ex,project.corporation_id).await?)}
pub(crate) async fn public<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow,notice:Notice)->Result<(),Error>{
 let retained=store::actor_ids(ex,&project.id).await?;
 let mut audience=managers(ex,project).await?;audience.extend_from_slice(&retained);audience.sort_unstable();audience.dedup();
 queue_public(outbox,project,&notice,audience,retained)
}
pub(crate) async fn created<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow,extension:&store::Project)->Result<(),Error>{
 let notice=Notice::Created{project:queries::snapshot(ex,project,extension).await?,admin:extension.acl.map_or(Access::NoAcl(true),Access::Acl)};
 queue_public(outbox,project,&notice,managers(ex,project).await?,Vec::new())
}
fn queue_public<E>(outbox:&mut Outbox<E>,project:&ProjectRow,notice:&Notice,allowed:Vec<i64>,mut retained:Vec<i64>)->Result<(),Error>{
 retained.sort_unstable();retained.dedup();
 let payload=encode_notice(notice).map_err(|e|Error::Internal(producer_error(e)))?;
 let target=Target::Corporation(u32::try_from(project.corporation_id).map_err(|_|Error::Invalid)?);
 let notice=GatewayNotice::new(target,&payload).map_err(|e|Error::Internal(producer_error(e)))?.with_retained_characters(retained.into()).restrict_corporation(None,allowed.into());
 outbox.notify_gateway(notice);Ok(())
}
pub(crate) async fn progressed<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow,current:u64)->Result<(),Error>{let count=store::counts(ex,&project.id).await?;public(ex,outbox,project,Notice::Progressed{project:model::uuid(&project.id)?,total_project_progress:current,total_contributors:u32::try_from(count.contributors).map_err(|_|Error::Invalid)?}).await}
pub(crate) fn contributed<E>(outbox:&mut Outbox<E>,project:&ProjectRow,character:i64,current:u64)->Result<(),Error>{private(outbox,character,Notice::ParticipantContributed{project:model::uuid(&project.id)?,participant:character,total_participant_progress:current})}
pub(crate) fn redeemed<E>(outbox:&mut Outbox<E>,project:&ProjectRow,character:i64)->Result<(),Error>{private(outbox,character,Notice::ParticipantRewardRedeemed{project:model::uuid(&project.id)?,participant:character})}
pub(crate) fn kicked<E>(outbox:&mut Outbox<E>,project:&ProjectRow,character:i64)->Result<(),Error>{private(outbox,character,Notice::ParticipantKicked{project:model::uuid(&project.id)?,participant:character})}
pub(crate) async fn added<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow)->Result<(),Error>{let c=store::counts(ex,&project.id).await?;public(ex,outbox,project,Notice::ParticipantAdded{project:model::uuid(&project.id)?,committed_participants:u32::try_from(c.committed).map_err(|_|Error::Invalid)?,total_participants:u32::try_from(c.total).map_err(|_|Error::Invalid)?}).await}
pub(crate) async fn removed<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow)->Result<(),Error>{let c=store::counts(ex,&project.id).await?;public(ex,outbox,project,Notice::ParticipantRemoved{project:model::uuid(&project.id)?,committed_participants:u32::try_from(c.committed).map_err(|_|Error::Invalid)?}).await}
pub(crate) async fn terminal<E:Send>(ex:&(impl Executor+?Sized),outbox:&mut Outbox<E>,project:&ProjectRow,status:&str)->Result<(),Error>{let id=model::uuid(&project.id)?;let notice=match status{"closed"=>Notice::Closed(id),"expired"=>Notice::Expired(id),"completed"=>Notice::Completed(id),_=>return Err(Error::Invalid)};public(ex,outbox,project,notice).await}
pub(crate) fn delivery_in(outbox:&mut Outbox,delivery:&str,character:i64,accepted:i64,returned:i64)->Result<(),Error>{let id=model::uuid(delivery)?;let notice=if accepted>0{Notice::ContributionSucceeded{delivery:id,contributed:u64::try_from(accepted).map_err(|_|Error::Invalid)?,remainder:u64::try_from(returned).map_err(|_|Error::Invalid)?}}else{Notice::ContributionFailed{delivery:id}};private(outbox,character,notice)}
impl<E:Send> infinity_social::access_groups::AclNotices for Outbox<E> {
 fn freelance_acl_deleted(&mut self,project:&str,acl:i64,characters:&[i64])->Result<(),infinity_service::call::CallError>{
  let project=model::uuid(project).map_err(infinity_service::call::CallError::from)?;
  for &character in characters{private(self,character,Notice::AclDeleted{project,acl}).map_err(infinity_service::call::CallError::from)?;}Ok(())
 }
}
