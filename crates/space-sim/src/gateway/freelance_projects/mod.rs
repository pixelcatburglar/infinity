//! Freelance project, versioned definition and asynchronous item-delivery gateway.
//! Mirrors the three public freelance API namespaces. One shared Lua gateway
//! capability invokes existing project kernels; no CDN/default-success fallback.
pub(crate) mod model;
mod decode;
mod encode;
mod definitions;
mod notices;
mod wire;
use std::sync::Arc;
use prost_reflect::DynamicMessage;
use super::{context::HandlerContext,error::{FailureCode,GatewayError},message};
use crate::{lua::{self,content::freelance_projects::NAMESPACE,gateway::{GatewayInvocationIdentity,GatewayMode,GatewayOperation}},services::projects::{self,Error,Resources},space::World};
pub(crate) const REQUESTS:&[&str]=&[
 "eve_public.freelance.project.api.CloseRequest","eve_public.freelance.project.api.CommitRequest","eve_public.freelance.project.api.CreateRequest",
 "eve_public.freelance.project.api.GetAllBroadcastedRequest","eve_public.freelance.project.api.GetAllActiveForCorporationRequest","eve_public.freelance.project.api.GetAllActiveRequest",
 "eve_public.freelance.project.api.GetCommitLimitsRequest","eve_public.freelance.project.api.GetAllCommittedRequest","eve_public.freelance.project.api.GetCreationPricesRequest","eve_public.freelance.project.api.GetCreationLimitsRequest",
 "eve_public.freelance.project.api.GetAllInactiveRequest","eve_public.freelance.project.api.GetParticipationDetailsRequest","eve_public.freelance.project.api.GetStatsRequest","eve_public.freelance.project.api.GetRequest","eve_public.freelance.project.api.GetForManagerRequest","eve_public.freelance.project.api.GetAllUnredeemedRequest",
 "eve_public.freelance.project.api.KickRequest","eve_public.freelance.project.api.RedeemRewardRequest","eve_public.freelance.project.api.ResignRequest",
 "eve_public.freelance.contributionmethod.definition.api.GetAllLatestRequest","eve_public.freelance.contributionmethod.definition.api.GetAllLatestWithinMajorRequest",
 "eve_public.freelance.contributionmethod.itemdelivery.api.DeliverRequest","eve_public.freelance.contributionmethod.itemdelivery.api.GetStatusRequest",
];
pub(crate) fn supported(name:&str)->bool{REQUESTS.contains(&name)}
pub(super) fn owns(name:&str)->bool{name.starts_with("eve_public.freelance.project.api.")||name.starts_with("eve_public.freelance.contributionmethod.definition.api.")||name.starts_with("eve_public.freelance.contributionmethod.itemdelivery.api.")}
pub(super) fn validate()->anyhow::Result<()>{
 for name in REQUESTS{anyhow::ensure!(message::message(name).is_some(),"missing freelance request {name}");let response=message::response_name(name).ok_or_else(||anyhow::anyhow!("invalid request name"))?;anyhow::ensure!(message::message(&response).is_some(),"missing freelance response {response}");}
 for(name,fields)in[("Created",&["project","attributes","admin_project_details"][..]),("Completed",&["project"][..]),("Closed",&["project"][..]),("Expired",&["project"][..]),("Progressed",&["project","total_project_progress","total_contributors"][..]),("ParticipantContributed",&["project","participant","total_participant_progress"][..]),("ParticipantRewardRedeemed",&["project","participant"][..]),("ParticipantKicked",&["project","participant"][..]),("ParticipantAdded",&["project","committed_participants","total_participants"][..]),("ParticipantRemoved",&["project","committed_participants"][..]),("AclDeleted",&["project","acl"][..])]{let d=message::message(&format!("eve_public.freelance.project.api.{name}Notice")).ok_or_else(||anyhow::anyhow!("missing freelance notice"))?;anyhow::ensure!(fields.iter().all(|f|d.get_field_by_name(f).is_some()),"incompatible freelance notice {name}");}
 for(name,fields)in[("ContributionSucceeded",&["delivery","contributed","remainder"][..]),("ContributionFailed",&["identifier"][..])]{let d=message::message(&format!("eve_public.freelance.contributionmethod.itemdelivery.api.{name}Notice")).ok_or_else(||anyhow::anyhow!("missing delivery notice"))?;anyhow::ensure!(fields.iter().all(|f|d.get_field_by_name(f).is_some()),"incompatible delivery notice {name}");}Ok(())
}
fn error(e:Error)->GatewayError{GatewayError::refusal(match e{Error::Invalid=>FailureCode::BadRequest,Error::Forbidden|Error::WalletAccessForbidden=>FailureCode::Forbidden,Error::NotFound=>FailureCode::NotFound,Error::Conflict=>FailureCode::Conflict,Error::Capacity=>FailureCode::Conflict,Error::InsufficientFunds=>FailureCode::BadRequest,Error::Unavailable=>FailureCode::NotImplemented,Error::Internal(e)=>return GatewayError::Internal(anyhow::anyhow!("{e:?}"))})}
pub(crate) fn encode_notice(n:&model::Notice)->Result<DynamicMessage,GatewayError>{notices::notice(n).map_err(GatewayError::Internal)}
pub(super) async fn handle(ctx:&HandlerContext<'_>,world:&Arc<World>,name:&str,request:&DynamicMessage,correlation:&[u8])->Result<DynamicMessage,GatewayError>{handle_at(ctx,world,name,request,correlation,infinity_core::time::filetime_now()).await}
pub(super) async fn handle_at(ctx:&HandlerContext<'_>,world:&Arc<World>,name:&str,request:&DynamicMessage,correlation:&[u8],at:i64)->Result<DynamicMessage,GatewayError>{
 let user=ctx.require_user()?;let identity=ctx.require_online()?;let name=REQUESTS.iter().copied().find(|v|*v==name).ok_or_else(||GatewayError::refusal(FailureCode::NotImplemented))?;
 let pin=lua::content_policy(NAMESPACE).map_err(|e|GatewayError::Internal(anyhow::anyhow!("{e:?}")))?;
 let operation=decode::decode(name,request).map_err(|_|GatewayError::refusal(FailureCode::BadRequest))?;
 let mode=match &operation{model::Request::Close(_)|model::Request::Commit(_)|model::Request::Create(_)|model::Request::Kick{..}|model::Request::Redeem(_)|model::Request::Resign(_)|model::Request::Deliver(_)=>GatewayMode::Commit,_=>GatewayMode::Read};
 let application=ctx.application_instance_uuid.ok_or_else(||GatewayError::refusal(FailureCode::BadRequest))?;
 let invocation=GatewayInvocationIdentity{user_id:Some(user),character_id:Some(identity.char_id),correlation_uuid:correlation.try_into().ok()};
 let mut resources=Resources::from_world(world).map_err(error)?;resources.request_policy=Some(pin.clone());
 let operation:GatewayOperation=Box::new(move||Box::pin(async move{let result=projects::freelance::execute(resources,identity,user,application,operation,at).await.map_err(error)?;wire::response(name,result)}));
 pin.project_gateway(name,request,invocation,mode,operation).await
}
