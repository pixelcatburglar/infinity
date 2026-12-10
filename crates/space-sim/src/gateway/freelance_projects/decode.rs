//! Exact freelance request decoding, including absent message and oneof arms.
//! Mirrors public project/definition/itemdelivery descriptors; no authorization.
use anyhow::{Context, Result, ensure};
use prost::Message;
use prost_reflect::{DynamicMessage, Value};
use super::model::*;
use crate::gateway::message::{msg_field, str_field, TIMESTAMP_MIN, TIMESTAMP_MAX};
use crate::lua::content::{corporation_projects::model::{Currency, Duration, ExactScalar, Limit, Multiplier, Timestamp, NANOS_PER_UNIT}, freelance_projects::model::*};
fn required(m:&DynamicMessage,f:&str)->Result<DynamicMessage>{ensure!(m.has_field_by_name(f),"missing {f}");msg_field(m,f).context("invalid message")}
fn unsigned(m:&DynamicMessage,f:&str)->Result<u64>{m.get_field_by_name(f).and_then(|v|v.as_u64().or_else(||v.as_u32().map(u64::from))).context("invalid unsigned integer")}
fn signed(m:&DynamicMessage,f:&str)->Result<i64>{m.get_field_by_name(f).and_then(|v|v.as_i64()).context("invalid signed integer")}
fn i32_field(m:&DynamicMessage,f:&str)->Result<i32>{m.get_field_by_name(f).and_then(|v|v.as_i32()).context("invalid integer")}
fn boolean(m:&DynamicMessage,f:&str)->Result<bool>{m.get_field_by_name(f).and_then(|v|v.as_bool()).context("invalid boolean")}
fn enumeration(m:&DynamicMessage,f:&str)->Result<i32>{m.get_field_by_name(f).and_then(|v|v.as_enum_number()).context("invalid enum")}
fn list(m:&DynamicMessage,f:&str)->Result<Vec<DynamicMessage>>{let v=m.get_field_by_name(f).context("missing list")?;let Value::List(v)=v.as_ref() else{anyhow::bail!("invalid list")};v.iter().map(|v|v.as_message().cloned().context("invalid message list")).collect()}
fn strings(m:&DynamicMessage,f:&str)->Result<Vec<String>>{let v=m.get_field_by_name(f).context("missing list")?;let Value::List(v)=v.as_ref() else{anyhow::bail!("invalid list")};v.iter().map(|v|v.as_str().map(str::to_owned).context("invalid string list")).collect()}
fn sequential(m:&DynamicMessage,f:&str)->Result<i64>{i64::try_from(unsigned(&required(m,f)?,"sequential")?).context("identifier out of range")}
fn id(m:&DynamicMessage,f:&str)->Result<Id>{let m=required(m,f)?;let v=m.get_field_by_name("uuid").context("missing UUID")?;v.as_bytes().context("invalid UUID")?.as_ref().try_into().context("invalid UUID length")}
fn page(m:&DynamicMessage)->Result<Page>{match msg_field(m,"page").filter(|_|m.has_field_by_name("page")){Some(p)=>Ok(Page{size:u32::try_from(unsigned(&p,"size")?)?,token:str_field(&p,"token")}),None=>Ok(Page{size:0,token:String::new()})}}
fn timestamp(m:&DynamicMessage)->Result<Timestamp>{let t=Timestamp{seconds:signed(m,"seconds")?,nanos:i32_field(m,"nanos")?};ensure!((TIMESTAMP_MIN..=TIMESTAMP_MAX).contains(&t.seconds)&&(0..NANOS_PER_UNIT as i32).contains(&t.nanos),"invalid timestamp");Ok(t)}
fn currency(m:&DynamicMessage)->Result<Currency>{let c=Currency{units:signed(m,"units")?,nanos:i32_field(m,"nanos")?};c.validate()?;Ok(c)}
fn limit(m:&DynamicMessage,unlimited:&str,limited:&str)->Result<Option<Limit>>{if m.has_field_by_name(unlimited){Ok(Some(Limit::Unlimited(boolean(m,unlimited)?)))}else if m.has_field_by_name(limited){Ok(Some(Limit::Limited(unsigned(m,limited)?)))}else{Ok(None)}}
fn age(m:&DynamicMessage)->Result<AgeRestriction>{Ok(AgeRestriction{minimum:limit(m,"no_min_age","min_age")?,maximum:limit(m,"no_max_age","max_age")?})}
fn access(m:&DynamicMessage)->Result<Option<Access>>{if m.has_field_by_name("acl"){Ok(Some(Access::Acl(sequential(m,"acl")?)))}else if m.has_field_by_name("no_acl"){Ok(Some(Access::NoAcl(boolean(m,"no_acl")?)))}else{Ok(None)}}
fn optional<T>(m:&DynamicMessage,f:&str,decode:impl FnOnce(&DynamicMessage)->Result<T>)->Result<Option<T>>{if !m.has_field_by_name(f){return Ok(None)}decode(&required(m,f)?).map(Some)}
fn entries(m:&DynamicMessage)->Result<Vec<MatcherEntry>>{list(m,"values")?.iter().map(|v|Ok(MatcherEntry{value_type:str_field(v,"value_type"),values:strings(v,"values")?})).collect()}
fn version(m:&DynamicMessage)->Result<Version>{Ok(Version{major:u32::try_from(unsigned(m,"major")?)?,minor:u32::try_from(unsigned(m,"minor")?)?,patch:u32::try_from(unsigned(m,"patch")?)?})}
fn configuration(m:&DynamicMessage)->Result<Configuration>{
 let mut parameters=Vec::new();
 for p in list(m,"parameters")?{let value=if p.has_field_by_name("matcher"){Some(ParameterValue::Matcher(entries(&required(&p,"matcher")?)?))}else if p.has_field_by_name("options"){Some(ParameterValue::Options(strings(&required(&p,"options")?,"selected")?))}else if p.has_field_by_name("boolean"){Some(ParameterValue::Boolean(boolean(&required(&p,"boolean")?,"value")?))}else if p.has_field_by_name("corporation_item_delivery"){let d=required(&p,"corporation_item_delivery")?;Some(ParameterValue::Delivery{item_type:entries(&required(&d,"item_type")?)?,locations:entries(&required(&d,"corporation_office_location")?)?})}else{None};parameters.push(ParameterConfiguration{key:str_field(&p,"key"),value});}
 Ok(Configuration{method:optional(m,"contribution_method",|v|Ok(str_field(v,"name")))?,version:optional(m,"version",version)?,parameters,wire:m.encode_to_vec()})
}
fn draft(m:&DynamicMessage)->Result<Draft>{Ok(Draft{
 name:str_field(m,"name"),description:str_field(m,"description"),target_progress:unsigned(m,"target_progress")?,career:enumeration(m,"career")?,deadline:optional(m,"deadline",timestamp)?,configuration:optional(m,"configuration",configuration)?,
 modifiers:optional(m,"contribution_modifiers",|v|Ok(Modifiers{per_participant:limit(v,"contributions_per_participant_unlimited","contributions_per_participant_limit")?,per_contribution:limit(v,"progress_per_contribution_unlimited","progress_per_contribution_limit")?,multiplier:if v.has_field_by_name("default_multiplier"){Some(Multiplier::Default(boolean(v,"default_multiplier")?))}else if v.has_field_by_name("scalar_multiplier"){Some(Multiplier::Scalar(ExactScalar::from_wire(v.get_field_by_name("scalar_multiplier").and_then(|v|v.as_f64()).context("invalid scalar")?)?))}else{None}}))?,
 restrictions:optional(m,"participation_restrictions",|v|Ok(Restrictions{age:optional(v,"age_restriction",age)?,max_committed_participants:u32::try_from(unsigned(v,"max_committed_participants")?)?}))?,
 broadcast_locations:optional(m,"broadcast_locations",|v|list(v,"solar_systems")?.iter().map(|v|i64::try_from(unsigned(v,"sequential")?).context("invalid system")).collect())?,
 reward:optional(m,"reward",|v|currency(&required(v,"payout_per_unit")?))?,expected_cost:optional(m,"expected_cost",|v|Ok(CreationCost{base_fee:currency(&required(v,"base_fee")?)?,broadcasting_fee:currency(&required(v,"broadcasting_fee")?)?,reward_deposit:currency(&required(v,"reward_deposit")?)?,total_cost:currency(&required(v,"total_cost")?)?}))?,access:access(m)?,
})}
pub(super) fn decode(name:&str,m:&DynamicMessage)->Result<Request>{
 let method=name.rsplit('.').next().context("invalid request name")?;
 if name.starts_with("eve_public.freelance.contributionmethod.definition.api."){let known=if m.has_field_by_name("known_version"){Some(KnownVersion::Known(version(&required(m,"known_version")?)?))}else if m.has_field_by_name("no_known_version"){Some(KnownVersion::NoKnown(boolean(m,"no_known_version")?))}else{None};return Ok(Request::Definitions{major:if method=="GetAllLatestWithinMajorRequest"{Some(u32::try_from(unsigned(m,"major")?)?)}else{None},known})}
 Ok(match method{
 "CreateRequest"=>Request::Create(draft(m)?),"CloseRequest"=>Request::Close(id(m,"project")?),"CommitRequest"=>Request::Commit(id(m,"project")?),"GetRequest"=>Request::Get(id(m,"project")?),"GetForManagerRequest"=>Request::Manager(id(m,"project")?),"GetAllActiveRequest"=>Request::Active,"GetAllCommittedRequest"=>Request::Committed,"GetCommitLimitsRequest"=>Request::CommitLimits,"GetCreationPricesRequest"=>Request::CreationPrices,"GetCreationLimitsRequest"=>Request::CreationLimits,
 "GetAllActiveForCorporationRequest"=>Request::ActiveForCorporation(sequential(m,"corporation")?),"GetAllBroadcastedRequest"=>Request::Broadcasted(list(m,"solar_systems")?.iter().map(|v|i64::try_from(unsigned(v,"sequential")?).context("invalid system")).collect::<Result<_>>()?),
 "GetAllInactiveRequest"=>{let d=required(m,"duration")?;let duration=Duration{seconds:signed(&d,"seconds")?,nanos:i32_field(&d,"nanos")?};ensure!(duration.seconds>=0&&(0..NANOS_PER_UNIT as i32).contains(&duration.nanos),"invalid duration");Request::Inactive{start:timestamp(&required(m,"start_time")?)?,duration,page:page(m)?}},
 "GetParticipationDetailsRequest"=>Request::Participants{project:id(m,"project")?,page:page(m)?},"GetStatsRequest"=>Request::Stats(list(m,"projects")?.iter().map(|v|{let b=v.get_field_by_name("uuid").context("missing UUID")?;b.as_bytes().context("invalid UUID")?.as_ref().try_into().context("invalid UUID length")}).collect::<Result<_>>()?),"GetAllUnredeemedRequest"=>Request::Unredeemed(page(m)?),"KickRequest"=>Request::Kick{project:id(m,"project")?,participant:sequential(m,"participant")?},"RedeemRewardRequest"=>Request::Redeem(id(m,"project")?),"ResignRequest"=>Request::Resign(id(m,"project")?),
 "DeliverRequest"=>Request::Deliver(DeliveryDraft{project:id(m,"project")?,delivery_location:optional(m,"delivery_location",|v|{if v.has_field_by_name("station"){Ok(Some(DeliveryLocation::Station(sequential(v,"station")?)))}else if v.has_field_by_name("structure"){Ok(Some(DeliveryLocation::Structure(sequential(v,"structure")?)))}else{Ok(None)}})?.flatten(),item:if m.has_field_by_name("item"){Some(sequential(m,"item")?)}else{None},quantity:u32::try_from(unsigned(m,"quantity")?)?,item_location:optional(m,"item_location",|v|Ok(ItemLocation{item:sequential(v,"item")?,flag:i64::try_from(unsigned(&required(v,"flag")?,"value")?).context("flag out of range")?}))?}),"GetStatusRequest"=>Request::DeliveryStatus(id(m,"delivery")?),_=>anyhow::bail!("unsupported freelance request"),
 })
}
