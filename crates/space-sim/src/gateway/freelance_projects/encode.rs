//! Descriptor-backed full stored freelance project and scalar encoders.
//! Mirrors public Attributes/AdminDetails; no authorization or default synthesis.
use anyhow::Result;
use prost_reflect::{DynamicMessage, ReflectMessage, Value};
use super::model::*;
use crate::gateway::message::{self, child, named, nested, sequential, set};
use crate::lua::content::corporation_projects::model::{Currency, Limit, Multiplier, Timestamp};
pub(super) fn uuid(m:&mut DynamicMessage,f:&str,id:&Id)->Result<()>{let mut v=child(&m.descriptor(),f)?;set(&mut v,"uuid",Value::Bytes(id.to_vec().into()))?;nested(m,f,v)}
pub(super) fn empty(m:&mut DynamicMessage,f:&str)->Result<()>{let value=child(&m.descriptor(),f)?;nested(m,f,value)}
pub(super) fn time(m:&mut DynamicMessage,f:&str,t:Timestamp)->Result<()>{let mut v=child(&m.descriptor(),f)?;set(&mut v,"seconds",Value::I64(t.seconds))?;set(&mut v,"nanos",Value::I32(t.nanos))?;nested(m,f,v)}
pub(super) fn currency(m:&mut DynamicMessage,f:&str,c:Currency)->Result<()>{c.validate()?;let mut v=child(&m.descriptor(),f)?;set(&mut v,"units",Value::I64(c.units))?;set(&mut v,"nanos",Value::I32(c.nanos))?;nested(m,f,v)}
pub(super) fn access(m:&mut DynamicMessage,a:&Access)->Result<()>{match a{Access::Acl(id)=>sequential(m,"acl",u64::try_from(*id)?),Access::NoAcl(b)=>set(m,"no_acl",Value::Bool(*b))}}
fn limit(m:&mut DynamicMessage,u:&str,l:&str,v:&Option<Limit>)->Result<()>{match v{Some(Limit::Unlimited(b))=>set(m,u,Value::Bool(*b)),Some(Limit::Limited(n))=>set(m,l,Value::U64(*n)),None=>Ok(())}}
pub(super) fn age(m:&mut DynamicMessage,a:&AgeRestriction)->Result<()>{limit(m,"no_min_age","min_age",&a.minimum)?;limit(m,"no_max_age","max_age",&a.maximum)}
pub(super) fn ids(m:&mut DynamicMessage,f:&str,values:&[Id])->Result<()>{let values=values.iter().map(|id|{let mut v=child(&m.descriptor(),f)?;set(&mut v,"uuid",Value::Bytes(id.to_vec().into()))?;Ok(Value::Message(v))}).collect::<Result<_>>()?;set(m,f,Value::List(values))}
pub(super) fn sequential_list(m:&mut DynamicMessage,f:&str,values:&[i64])->Result<()>{let values=values.iter().map(|id|{let mut v=child(&m.descriptor(),f)?;let descriptor=v.descriptor();let field=descriptor.get_field_by_name("sequential").ok_or_else(||anyhow::anyhow!("missing sequential"))?;let id=u64::try_from(*id)?;let value=match field.kind(){prost_reflect::Kind::Uint32=>Value::U32(u32::try_from(id)?),prost_reflect::Kind::Uint64=>Value::U64(id),_=>anyhow::bail!("invalid sequential type")};set(&mut v,"sequential",value)?;Ok(Value::Message(v))}).collect::<Result<_>>()?;set(m,f,Value::List(values))}
pub(super) fn next(m:&mut DynamicMessage,token:&str)->Result<()>{let mut p=child(&m.descriptor(),"next_page")?;set(&mut p,"token",Value::String(token.to_owned()))?;nested(m,"next_page",p)}
pub(super) fn project(p:&ProjectSnapshot)->Result<DynamicMessage>{
 let mut m=named("eve_public.freelance.project.Attributes")?;sequential(&mut m,"owner",u64::try_from(p.owner)?)?;sequential(&mut m,"creator",u64::try_from(p.creator)?)?;
 set(&mut m,"state",Value::EnumNumber(p.state))?;set(&mut m,"name",Value::String(p.draft.name.clone()))?;set(&mut m,"description",Value::String(p.draft.description.clone()))?;set(&mut m,"career",Value::EnumNumber(p.draft.career))?;
 if let Some(t)=p.draft.deadline{time(&mut m,"deadline",t)?}time(&mut m,"created",p.created)?;if let Some(t)=p.finished{time(&mut m,"finish_time",t)?}else{set(&mut m,"not_finished",Value::Bool(true))?}
 set(&mut m,"target_progress",Value::U64(p.draft.target_progress))?;set(&mut m,"current_progress",Value::U64(p.stats.current_progress))?;set(&mut m,"committed_participants",Value::U32(p.stats.committed_participants))?;set(&mut m,"total_participants",Value::U32(p.stats.total_participants))?;set(&mut m,"total_contributors",Value::U32(p.stats.total_contributors))?;
 if let Some(v)=&p.draft.modifiers{let mut x=child(&m.descriptor(),"contribution_modifiers")?;limit(&mut x,"contributions_per_participant_unlimited","contributions_per_participant_limit",&v.per_participant)?;limit(&mut x,"progress_per_contribution_unlimited","progress_per_contribution_limit",&v.per_contribution)?;match &v.multiplier{Some(Multiplier::Default(b))=>set(&mut x,"default_multiplier",Value::Bool(*b))?,Some(Multiplier::Scalar(s))=>set(&mut x,"scalar_multiplier",Value::F64(f64::from_bits(s.bits)))?,None=>{}}nested(&mut m,"contribution_modifiers",x)?;}
 if let Some(v)=&p.draft.restrictions{let mut x=child(&m.descriptor(),"participation_restrictions")?;set(&mut x,"max_committed_participants",Value::U32(v.max_committed_participants))?;if let Some(a)=&v.age{let mut y=child(&x.descriptor(),"age_restriction")?;age(&mut y,a)?;nested(&mut x,"age_restriction",y)?;}nested(&mut m,"participation_restrictions",x)?;}
 if let Some(v)=&p.draft.broadcast_locations{let mut x=child(&m.descriptor(),"broadcast_locations")?;sequential_list(&mut x,"solar_systems",v)?;nested(&mut m,"broadcast_locations",x)?;}
 if let Some(v)=p.draft.reward{let mut x=child(&m.descriptor(),"reward")?;currency(&mut x,"payout_per_unit",v)?;nested(&mut m,"reward",x)?;}
 if let Some(v)=&p.draft.configuration{let d=message::message("eve_public.freelance.contributionmethod.Configuration").ok_or_else(||anyhow::anyhow!("missing configuration"))?;nested(&mut m,"configuration",DynamicMessage::decode(d,v.wire.as_slice())?)?;}
 Ok(m)
}
