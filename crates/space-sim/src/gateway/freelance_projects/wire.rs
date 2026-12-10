//! Exact freelance response oneofs and status-bearing business refusals.
//! Mirrors the public project/definition/itemdelivery API; privacy is enforced
//! by authorized kernel DTOs. Stats deliberately has no redacted producer.
use anyhow::Result;
use prost_reflect::{DynamicMessage,ReflectMessage,Value};
use super::{model::*,encode::*,definitions};
use crate::gateway::{error::{FailureCode,GatewayError},message::{self,child,nested,sequential,set}};
fn code(status:u32)->Result<FailureCode>{Ok(match status{304=>FailureCode::NotModified,400=>FailureCode::BadRequest,401=>FailureCode::Unauthorized,403=>FailureCode::Forbidden,404=>FailureCode::NotFound,409=>FailureCode::Conflict,410=>FailureCode::Gone,412=>FailureCode::PreconditionFailed,501=>FailureCode::NotImplemented,_=>anyhow::bail!("invalid business response status")})}
pub(super) fn response(name:&str,value:Response)->Result<DynamicMessage,GatewayError>{
 let mut m=message::response_for(name).map_err(GatewayError::Internal)?;
 let mut failure=None;
 let encode=||->Result<()>{match value{
 Response::Empty=>{let field=match name.rsplit('.').next(){Some("CloseRequest")=>Some("closed"),Some("CommitRequest")=>Some("committed"),Some("ResignRequest")=>Some("resigned"),Some("KickRequest")=>Some("kicked"),Some("RedeemRewardRequest")=>None,_=>anyhow::bail!("invalid empty freelance response")};if let Some(f)=field{empty(&mut m,f)?;}},
 Response::Created(id)=>{let mut v=child(&m.descriptor(),"created")?;uuid(&mut v,"project",&id)?;nested(&mut m,"created",v)?;},
 Response::Details(d)=>{nested(&mut m,"project",project(&d.project)?)?;set(&mut m,"state",Value::EnumNumber(d.state))?;set(&mut m,"progress",Value::U64(d.progress))?;set(&mut m,"units_unredeemed",Value::U64(d.units_unredeemed))?;if let Some(a)=d.admin{let mut v=child(&m.descriptor(),"admin_project_details")?;access(&mut v,&a)?;nested(&mut m,"admin_project_details",v)?;}},
 Response::Projects{ids:values,next:token}=>{ids(&mut m,"projects",&values)?;if let Some(token)=token{next(&mut m,&token)?;}},
 Response::Broadcasted(values)=>{let values=values.iter().map(|(system,projects)|{let mut v=child(&m.descriptor(),"broadcasted")?;sequential(&mut v,"solar_system",u64::try_from(*system)?)?;ids(&mut v,"projects",projects)?;Ok(Value::Message(v))}).collect::<Result<_>>()?;set(&mut m,"broadcasted",Value::List(values))?;},
 Response::CommitLimits{max_committed_participants_per_project:v}=>set(&mut m,"max_committed_participants_per_project",Value::U32(v))?,
 Response::CreationPrices{base_fee_per_day, broadcasting_fee_per_day_per_location}=>{let mut v=child(&m.descriptor(),"prices")?;currency(&mut v,"base_fee_per_day",base_fee_per_day)?;currency(&mut v,"broadcasting_fee_per_day_per_location",broadcasting_fee_per_day_per_location)?;nested(&mut m,"prices",v)?;},
 Response::CreationLimits(v)=>{for(f,n)in[("max_active_projects_per_corporation",v.max_active_projects_per_corporation),("max_active_projects_broadcast_per_system",v.max_active_projects_broadcast_per_system),("max_character_age_days",v.max_character_age_days),("max_broadcasting_locations_per_project",v.max_broadcasting_locations_per_project),("max_committed_participants_per_project",v.max_committed_participants_per_project)]{set(&mut m,f,Value::U32(n))?;}set(&mut m,"max_contribution_multiplier",Value::F64(f64::from_bits(v.max_contribution_multiplier.bits)))?;let mut duration=child(&m.descriptor(),"max_project_duration")?;set(&mut duration,"seconds",Value::I64(v.max_project_duration.seconds))?;set(&mut duration,"nanos",Value::I32(v.max_project_duration.nanos))?;nested(&mut m,"max_project_duration",duration)?;},
 Response::Participants{participants,next:token}=>{let values=participants.iter().map(|p|{let mut v=child(&m.descriptor(),"participants")?;sequential(&mut v,"character",u64::try_from(p.character)?)?;set(&mut v,"state",Value::EnumNumber(p.state))?;set(&mut v,"progress",Value::U64(p.progress))?;Ok(Value::Message(v))}).collect::<Result<_>>()?;set(&mut m,"participants",Value::List(values))?;next(&mut m,&token)?;},
 Response::Stats(stats)=>{let values=stats.iter().map(|s|{let mut v=child(&m.descriptor(),"project_stats")?;uuid(&mut v,"project",&s.project)?;set(&mut v,"current_progress",Value::U64(s.current_progress))?;set(&mut v,"committed_participants",Value::U32(s.committed_participants))?;set(&mut v,"total_participants",Value::U32(s.total_participants))?;set(&mut v,"total_contributors",Value::U32(s.total_contributors))?;Ok(Value::Message(v))}).collect::<Result<_>>()?;set(&mut m,"project_stats",Value::List(values))?;},
 Response::Definitions{version,definitions:values}=>{definitions::version(&mut m,"version",version)?;let values=values.iter().map(|d|definitions::encode(&m,d)).collect::<Result<_>>()?;set(&mut m,"definitions",Value::List(values))?;},
 Response::NotModified=>failure=Some((FailureCode::NotModified,"NOT_MODIFIED")),Response::NoDefinitions=>failure=Some((FailureCode::NotFound,"NOT_FOUND")),
 Response::Refused{status,status_message,reason}=>{refusal(&mut m,&reason)?;failure=Some((code(status)?,status_message));},
 Response::Escrowed(id)=>{let mut v=child(&m.descriptor(),"escrowed")?;uuid(&mut v,"delivery",&id)?;nested(&mut m,"escrowed",v)?;},
 Response::DeliveryStatus(status)=>match status{DeliveryStatus::Escrowed=>empty(&mut m,"escrowed")?,DeliveryStatus::Failed=>empty(&mut m,"failed")?,DeliveryStatus::Succeeded{quantity_delivered,quantity_returned}=>{let mut v=child(&m.descriptor(),"succeeded")?;set(&mut v,"quantity_delivered",Value::U32(quantity_delivered))?;set(&mut v,"quantity_returned",Value::U32(quantity_returned))?;nested(&mut m,"succeeded",v)?;}},
 Response::DeliveryError(error)=>{delivery_error(&mut m,&error)?;failure=Some((FailureCode::BadRequest,"BAD_REQUEST"));},
 }Ok(())};
 encode().map_err(GatewayError::Internal)?;
 if let Some((code,message))=failure{Err(GatewayError::Response{code,message,payload:m})}else{Ok(m)}
}
fn refusal(m:&mut DynamicMessage,r:&Refusal)->Result<()>{
 let f=match r{Refusal::Unspecified=>"unspecified_error",Refusal::CannotManageProjects=>"cannot_manage_projects",Refusal::InvalidProjectState=>"invalid_project_state",Refusal::InvalidParticipationState=>"invalid_participation_state",Refusal::MaxActiveProjects{..}=>"max_active_projects_per_corporation_reached",Refusal::InvalidBroadcastingLocations(_)=>"invalid_broadcasting_locations",Refusal::MaxBroadcastProjects{..}=>"max_active_projects_broadcast_per_system_reached",Refusal::OutdatedMethods=>"outdated_contribution_methods",Refusal::OutdatedCost=>"outdated_project_cost",Refusal::CannotManageAcl=>"cannot_manage_acl",Refusal::MaxCommittedParticipants=>"max_committed_participants_per_project",Refusal::MaxCommittedProjects=>"max_projects_committed_per_participant",Refusal::InvalidCharacterAge(_)=>"invalid_character_age",Refusal::Restricted=>"restricted"};
 if f=="unspecified_error"{return set(m,f,Value::Bool(true))}let mut v=child(&m.descriptor(),f)?;
 match r{
 Refusal::MaxActiveProjects{limit}=>set(&mut v,"limit",Value::U32(*limit))?,
 Refusal::InvalidBroadcastingLocations(systems)=>sequential_list(&mut v,"solar_systems",systems)?,
 Refusal::MaxBroadcastProjects{limit,solar_systems}=>{set(&mut v,"limit",Value::U32(*limit))?;sequential_list(&mut v,"solar_systems",solar_systems)?;},
 Refusal::InvalidCharacterAge(a)=>{let mut x=child(&v.descriptor(),"character_age_restriction")?;age(&mut x,a)?;nested(&mut v,"character_age_restriction",x)?;},
 _=>{},
 }nested(m,f,v)
}
fn delivery_error(m:&mut DynamicMessage,e:&DeliveryError)->Result<()>{
 let f=match e{DeliveryError::LocationDoesNotExist=>"delivery_location_does_not_exist",DeliveryError::LocationNotInFullPower=>"delivery_location_not_in_full_power",DeliveryError::CharacterNotDocked=>"character_not_docked",DeliveryError::ItemNotOwned=>"item_not_owned_by_deliverer",DeliveryError::InvalidItemLocation=>"invalid_item_location",DeliveryError::ItemNotFound=>"item_not_found_at_location",DeliveryError::InvalidItemType=>"invalid_item_type",DeliveryError::QuantityTooHigh{..}=>"quantity_too_high",DeliveryError::NotCommitted=>"character_not_committed",DeliveryError::NotAllowed=>"project_does_not_allow_item_delivery",DeliveryError::ProjectNotFound=>"project_does_not_exist"};
 let mut v=child(&m.descriptor(),f)?;
 if let DeliveryError::QuantityTooHigh{condition,max_quantity}=e{let f=match condition{QuantityCondition::Contribution=>"max_progress_per_contribution",QuantityCondition::Participant=>"max_remaining_participant_contributions",QuantityCondition::Project=>"max_remaining_project_contributions"};let mut x=child(&v.descriptor(),f)?;set(&mut x,"max_quantity",Value::U32(*max_quantity))?;nested(&mut v,f,x)?;}nested(m,f,v)
}
