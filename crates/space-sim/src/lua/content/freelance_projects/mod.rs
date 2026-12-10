//! Versioned authored freelance catalogue built once from resident static metadata.
//! Mirrors definition API and configuration parameters. The existing project policy
//! interpreter evaluates normalized predicates; no independent matching engine exists.
//! Retained packages contain resolved labels/constraints and never re-read new SDE.
//! Manual has no freelance mutation entrypoint; both faction-warfare complex
//! methods remain explicitly unpublished. Missing static display-only labels
//! use the authored generic label choices, never fabricated message identities.
pub(crate) mod model;
mod normalize;
mod creation;
use std::collections::{BTreeMap, BTreeSet};
use serde::{Deserialize, Serialize};
use infinity_config::lua::LuaConfig;
use mlua::Lua;
use super::{PinnedPolicy, corporation_projects::{self as engine, model::{Currency, Filter, Method}}};
use crate::{gateway::freelance_projects::model::{CreationLimits, KnownVersion, Response}, services::projects::Error};
use model::{Definition, OptionDefinition, Parameter, Version};
pub(crate) use creation::prepare_create;
pub(crate) const NAMESPACE:&str="freelance_projects";
pub(super) const COMPILER_IDENTITY:&str="freelance-projects-v1";
/// The complete source vocabulary, including unpublished methods.
const METHOD_COUNT:usize=22;
#[derive(Clone,Debug,Serialize,Deserialize)]
pub(crate) struct Prices { pub base_fee_per_day:Currency, pub broadcasting_fee_per_day_per_location:Currency }
#[derive(Clone,Debug,Serialize,Deserialize)]
pub(crate) struct Definitions {
 pub version:Version,pub source:String,pub engine:engine::Definitions,pub methods:Vec<Definition>,
 pub limits:CreationLimits,pub prices:Prices,pub skill_capacities:[u32;6],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodSpec { name:String,engine_method:Method,published:bool,producer:String,refusal:Option<String> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OptionSpec { value:Option<i64>, title:String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authored {
 version:Version,source:String,base_fee_per_day:Currency,broadcasting_fee_per_day_per_location:Currency,
 limits:CreationLimits,skill_capacities:[u32;6],minimum_lifetime_seconds:i64,maximum_lifetime_years:i64,
 scalar_min_bits:u64,scalar_max_bits:u64,methods:Vec<MethodSpec>,value_types:BTreeMap<String,BTreeMap<String,Filter>>,
 options:BTreeMap<String,BTreeMap<String,OptionSpec>>,default_options:BTreeMap<String,String>,
 boolean_labels:BTreeMap<String,BTreeMap<String,String>>,scalar_default_bits:u64,limit_fields_enabled:bool,default_max_entries:u32,
 default_labels:BTreeMap<String,String>,
}
fn parameter(p:&infinity_sde::contribution_methods::Parameter,a:&Authored,sde:&infinity_sde::Sde)->anyhow::Result<Parameter>{
 use anyhow::Context;
 let title=sde.localization.message_for_label(&p.title).with_context(||format!("missing parameter label {}",p.title))?;
 let description=sde.localization.message_for_label(&p.info).with_context(||format!("missing parameter label {}",p.info))?;
 let kind=if p.parameter_type=="capsuleer_involvement"{"boolean"}else if a.options.contains_key(&p.parameter_key){"options"}else{&p.parameter_type};
 let filters=a.value_types.get(&p.parameter_type).cloned().unwrap_or_default();
 anyhow::ensure!(kind=="boolean"||kind=="options"||!filters.is_empty(),"unmapped parameter type {}",p.parameter_type);
 let label=|path:&str|sde.localization.message_for_label(path).with_context(||format!("missing authored label {path}"));
 let options=a.options.get(&p.parameter_key).map(|values|values.iter().map(|(key,v)|Ok((key.clone(),OptionDefinition{value:v.value,title:label(&v.title)?}))).collect::<anyhow::Result<BTreeMap<_,_>>>()).transpose()?.unwrap_or_default();
 let boolean_labels=if kind=="boolean"{let labels=a.boolean_labels.get(&p.parameter_key).context("missing boolean definition")?;Some((label(labels.get("true").context("missing true label")?)?,label(labels.get("false").context("missing false label")?)?))}else{None};
 Ok(Parameter{key:p.parameter_key.clone(),kind:kind.to_owned(),optional:p.is_required==0,max_entries:p.max_entries.unwrap_or(a.default_max_entries),title,description,icon:p.icon.clone(),filters,options,default_option:a.default_options.get(&p.parameter_key).cloned(),boolean_labels,subparameters:Vec::new()})
}
pub(super) fn compile(lua:&Lua,source:&[u8],authored:&[u8],version:&str,config:&LuaConfig,sde:&infinity_sde::Sde)->mlua::Result<Definitions>{
 let build=||->anyhow::Result<Definitions>{
 let a:Authored=serde_json::from_slice(authored)?;
 anyhow::ensure!(format!("{}.{}.{}",a.version.major,a.version.minor,a.version.patch)==version&&a.methods.len()==METHOD_COUNT&&!a.source.is_empty()&&a.default_max_entries>0,"invalid freelance catalogue identity");
 let mut methods=Vec::with_capacity(METHOD_COUNT);let mut unique=BTreeSet::new();
 for spec in &a.methods{
 anyhow::ensure!(unique.insert(&spec.name)&&spec.published==spec.refusal.is_none()&&!spec.producer.is_empty(),"invalid method disposition");
 let metadata=sde.contribution_methods.get(&spec.name).ok_or_else(||anyhow::anyhow!("missing static method {}",spec.name))?;
 let default_label=|key:&str|->anyhow::Result<i64>{let path=a.default_labels.get(key).ok_or_else(||anyhow::anyhow!("missing authored label {key}"))?;sde.localization.message_for_label(path).ok_or_else(||anyhow::anyhow!("missing localization label {path}"))};
 let mut parameters=metadata.parameters.iter().map(|p|parameter(p,&a,sde)).collect::<anyhow::Result<Vec<_>>>()?;
 if spec.engine_method==Method::DeliverItem{
 anyhow::ensure!(parameters.len()==2,"invalid delivery metadata");
 let item=parameters.remove(0);let office=parameters.remove(0);
 parameters.push(Parameter{key:"delivery".into(),kind:"corporation_item_delivery".into(),optional:false,max_entries:1,title:item.title,description:item.description,icon:metadata.icon.clone(),filters:BTreeMap::new(),options:BTreeMap::new(),default_option:None,boolean_labels:None,subparameters:vec![item,office]});
 }
 methods.push(Definition{name:spec.name.clone(),engine_method:spec.engine_method,published:spec.published,producer:spec.producer.clone(),refusal:spec.refusal.clone(),unit:metadata.unit,title:metadata.title_id,description:metadata.description_id,progress:Some(metadata.progress_description_id.unwrap_or(default_label("progress")?)),target:Some(metadata.target_value_description_id.unwrap_or(default_label("target")?)),reward:Some(metadata.rewarding_description_id.unwrap_or(default_label("reward")?)),icon:metadata.icon.clone(),content_tags:metadata.content_tags.clone(),parameters,scalar_bits:(spec.engine_method==Method::ShipInsurance).then_some((a.scalar_default_bits,a.scalar_min_bits,a.scalar_max_bits)),limit_fields_enabled:a.limit_fields_enabled,unset_description:default_label("unset")?});
 }
 let engine=engine::Definitions{version:version.to_owned(),source:a.source.clone(),methods:methods.iter().map(|m|engine::MethodDefinition{method:m.engine_method,wire_fields:vec![m.name.clone()],enabled:m.published,source:m.producer.clone(),filters:BTreeMap::new()}).collect(),scalar_min_bits:a.scalar_min_bits,scalar_max_bits:a.scalar_max_bits,minimum_lifetime_seconds:a.minimum_lifetime_seconds,maximum_lifetime_years:a.maximum_lifetime_years,scalar_methods:vec![Method::ShipInsurance]};
 Ok(Definitions{version:a.version,source:a.source,engine,methods,limits:a.limits,prices:Prices{base_fee_per_day:a.base_fee_per_day,broadcasting_fee_per_day_per_location:a.broadcasting_fee_per_day_per_location},skill_capacities:a.skill_capacities})
 };
 let result=build().map_err(mlua::Error::external)?;validate(lua,source,&result,version,config)?;Ok(result)
}
fn validate(lua:&Lua,source:&[u8],d:&Definitions,version:&str,config:&LuaConfig)->mlua::Result<()>{
 if d.methods.len()!=METHOD_COUNT||format!("{}.{}.{}",d.version.major,d.version.minor,d.version.patch)!=version||d.engine.version!=version||d.engine.methods.len()!=METHOD_COUNT{return Err(mlua::Error::runtime("invalid retained freelance catalogue"))}
 let check=||->anyhow::Result<()>{
     d.prices.base_fee_per_day.validate()?;d.prices.broadcasting_fee_per_day_per_location.validate()?;
     anyhow::ensure!(d.prices.base_fee_per_day.nanounits()>=0&&d.prices.broadcasting_fee_per_day_per_location.nanounits()>=0,"negative freelance fees");
     anyhow::ensure!(d.engine.minimum_lifetime_seconds>0&&d.limits.max_project_duration.seconds>=d.engine.minimum_lifetime_seconds&&d.limits.max_project_duration.nanos==0,"invalid freelance lifetime");
     anyhow::ensure!(d.limits.max_active_projects_per_corporation>0&&d.limits.max_active_projects_broadcast_per_system>0&&d.limits.max_broadcasting_locations_per_project>0&&d.limits.max_committed_participants_per_project>0,"invalid freelance capacities");
     let scalar=engine::model::ExactScalar::from_wire(f64::from_bits(d.limits.max_contribution_multiplier.bits))?;
     anyhow::ensure!(scalar==d.limits.max_contribution_multiplier,"inconsistent freelance multiplier");
     anyhow::ensure!(d.methods.iter().all(|m|m.title>0&&m.description>0&&m.progress.is_some_and(|v|v>0)&&m.target.is_some_and(|v|v>0)&&m.reward.is_some_and(|v|v>0)&&m.unset_description>0),"incomplete freelance labels");
     Ok(())
 };
 check().map_err(mlua::Error::external)?;
 engine::policy::validate(lua,source,config)
}
pub(super) fn rebuild(lua:&Lua,source:&[u8],data:&[u8],version:&str,config:&LuaConfig)->mlua::Result<Definitions>{let d:Definitions=serde_json::from_slice(data).map_err(mlua::Error::external)?;validate(lua,source,&d,version,config)?;Ok(d)}
pub(crate) fn definitions(pin:&PinnedPolicy,policies:&crate::lua::RetainedPolicies,major:Option<u32>,known:Option<KnownVersion>)->Result<Response,Error>{
 let current=pin.freelance_projects().ok_or(Error::Unavailable)?;
 let mut selected=(current.version,pin.clone());
 if let Some(major)=major{
     let mut latest=None;
     for row in policies.activations(NAMESPACE).iter(){
         let mut parts=row.version.split('.');
         let mut next=||parts.next().ok_or(Error::Unavailable)?.parse::<u32>().map_err(|_|Error::Unavailable);
         let version=Version{major:next()?,minor:next()?,patch:next()?};
         if parts.next().is_some(){return Err(Error::Unavailable)}
         if version.major==major&&latest.as_ref().is_none_or(|(v,_)|version>*v){latest=Some((version,row.version.clone()));}
     }
     if current.version.major==major&&latest.as_ref().is_none_or(|(v,_)|current.version>*v){latest=Some((current.version,pin.version().to_owned()));}
     let Some((version,text))=latest else{return Ok(Response::NoDefinitions)};
     selected=(version,policies.resolve(NAMESPACE,&text)?);
 }
 let known=match known{Some(KnownVersion::Known(v))=>Some(v),Some(KnownVersion::NoKnown(true))=>None,_=>return Err(Error::Invalid)};
 if known==Some(selected.0){return Ok(Response::NotModified)}
 let d=selected.1.freelance_projects().ok_or(Error::Unavailable)?;
 Ok(Response::Definitions{version:d.version,definitions:d.methods.iter().filter(|m|m.published).cloned().collect()})
}
