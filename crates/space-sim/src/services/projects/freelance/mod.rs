//! The single typed freelance request kernel behind authenticated content dispatch.
//! Mirrors all project, definition and itemdelivery requests. Every mutation delegates
//! to canonical business operations; unknown state never becomes default success.
pub(crate) mod create;
pub(crate) mod queries;
pub(crate) mod participation;
pub(crate) mod notices;
pub(crate) mod delivery;
pub(crate) mod delivery_job;
pub(crate) mod terminal;
use infinity_service::{identity::Identity,corporation};
use infinity_storage::dao::projects::freelance::Scope;
use crate::gateway::freelance_projects::model::{Page,Request,Response,Refusal};
use super::{Resources,Error,model,rewards};
/// Retained authored-policy namespace, not a separately funded project engine.
pub(crate) const NAMESPACE:&str="freelance_projects";
pub(super) fn refused(reason:Refusal)->Response{Response::Refused{status:409,status_message:"FreelanceProjectRefused",reason}}
pub(crate) async fn execute(resources:Resources,identity:Identity,user:i64,application:[u8;16],request:Request,at:i64)->Result<Response,Error>{
 if identity.char_id<=0||user<=0{return Err(Error::Forbidden)}
 match request{
  Request::Create(draft)=>create::create(&resources,&identity,user,application,draft,at).await,
  Request::Close(id)=>terminal::close(&resources,&identity,&model::id_text(&id),at).await,
  Request::Commit(id)=>participation::commit(&resources,&identity,&model::id_text(&id),at).await,
  Request::Kick{project,participant}=>participation::leave(&resources,&identity,&model::id_text(&project),Some(participant),at).await,
  Request::Resign(id)=>participation::leave(&resources,&identity,&model::id_text(&id),None,at).await,
  Request::Redeem(id)=>{queries::authorized(&resources,&identity,&model::id_text(&id)).await?;rewards::redeem(&resources,&identity,&model::id_text(&id)).await?;Ok(Response::Empty)},
  Request::Get(id)=>Ok(Response::Details(queries::get(&resources,&identity,&model::id_text(&id),false).await?)),
  Request::Manager(id)=>Ok(Response::Details(queries::get(&resources,&identity,&model::id_text(&id),true).await?)),
  Request::ActiveForCorporation(owner)=>Ok(Response::Projects{ids:queries::active(&resources,&identity,Some(owner),false).await?,next:None}),
  Request::Active=>Ok(Response::Projects{ids:queries::active(&resources,&identity,None,true).await?,next:None}),
  Request::Committed=>{let mut ids=Vec::new();let mut token=String::new();loop{let(mut chunk,next)=queries::page(&resources,&identity,Scope::Committed(identity.char_id),"committed".into(),&Page{size:model::MAX_PAGE,token},false).await?;ids.append(&mut chunk);if next.is_empty(){break}token=next;}Ok(Response::Projects{ids,next:None})},
  Request::Broadcasted(systems)=>{let mut result=Vec::with_capacity(systems.len());for system in systems{if resources.sde.map.system(system).is_none(){return Err(Error::Invalid)}let mut ids=Vec::new();let mut token=String::new();loop{let(mut chunk,next)=queries::page(&resources,&identity,Scope::Broadcast(system),format!("broadcast:{system}"),&Page{size:model::MAX_PAGE,token},false).await?;ids.append(&mut chunk);if next.is_empty(){break}token=next;}result.push((system,ids));}Ok(Response::Broadcasted(result))},
  Request::Unredeemed(page)=>{let(ids,next)=queries::page(&resources,&identity,Scope::Unredeemed(identity.char_id),"unredeemed".into(),&page,false).await?;Ok(Response::Projects{ids,next:Some(next)})},
  Request::Inactive{start,duration,page}=>{
   let authority=corporation::load(&resources.db,identity.char_id).await?.filter(|a|a.live).ok_or(Error::Forbidden)?;
   let end=model::interval_end(start,duration)?;let start=model::filetime(start)?;
   let(ids,next)=queries::page(&resources,&identity,Scope::Inactive{corporation:authority.corporation,start,end},format!("inactive:{}:{start}:{end}",authority.corporation),&page,true).await?;Ok(Response::Projects{ids,next:Some(next)})
  },
  Request::Participants{project,page}=>{let(participants,next)=queries::participants(&resources,&identity,&model::id_text(&project),&page).await?;Ok(Response::Participants{participants,next})},
  Request::Stats(ids)=>{let mut stats=Vec::with_capacity(ids.len());for id in ids{match queries::authorized(&resources,&identity,&model::id_text(&id)).await{Ok((row,_))=>stats.push(queries::stats(&resources.db,&row).await?),Err(Error::NotFound)=>{},Err(e)=>return Err(e)}}Ok(Response::Stats(stats))},
  Request::CommitLimits=>{let pin=resources.request_policy.as_ref().ok_or(Error::Unavailable)?;let definitions=pin.freelance_projects().ok_or(Error::Unavailable)?;Ok(Response::CommitLimits{max_committed_participants_per_project:definitions.limits.max_committed_participants_per_project})},
  Request::CreationLimits=>{let pin=resources.request_policy.as_ref().ok_or(Error::Unavailable)?;Ok(Response::CreationLimits(pin.freelance_projects().ok_or(Error::Unavailable)?.limits.clone()))},
  Request::CreationPrices=>{let pin=resources.request_policy.as_ref().ok_or(Error::Unavailable)?;let prices=&pin.freelance_projects().ok_or(Error::Unavailable)?.prices;Ok(Response::CreationPrices{base_fee_per_day:prices.base_fee_per_day,broadcasting_fee_per_day_per_location:prices.broadcasting_fee_per_day_per_location})},
  Request::Definitions{major,known}=>crate::lua::content::freelance_projects::definitions(resources.request_policy.as_ref().ok_or(Error::Unavailable)?,&resources.policies,major,known),
  Request::Deliver(draft)=>delivery::deliver(&resources,&identity,draft).await,
  Request::DeliveryStatus(id)=>delivery::status(&resources,&identity,&id).await,
 }
}
