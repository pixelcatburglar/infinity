//! Definition response encoding from resolved immutable native label references.
//! Mirrors freelance definition Attributes and parameter classes. Server-authored
//! publication and defaults are explicit, with no CDN or fabricated localization.
use anyhow::Result;
use prost_reflect::{DynamicMessage,ReflectMessage,Value};
use crate::{gateway::message::{child,nested,sequential,set},lua::content::freelance_projects::model::{Definition,Parameter,Version}};
pub(super) fn version(m:&mut DynamicMessage,f:&str,v:Version)->Result<()>{let mut x=child(&m.descriptor(),f)?;set(&mut x,"major",Value::U32(v.major))?;set(&mut x,"minor",Value::U32(v.minor))?;set(&mut x,"patch",Value::U32(v.patch))?;nested(m,f,x)}
fn icon(m:&mut DynamicMessage,f:&str,s:&str)->Result<()>{let mut x=child(&m.descriptor(),f)?;set(&mut x,"name",Value::String(s.to_owned()))?;nested(m,f,x)}
fn labels(m:&mut DynamicMessage,p:&Parameter)->Result<()>{sequential(m,"title",u64::try_from(p.title)?)?;sequential(m,"description",u64::try_from(p.description)?)?;icon(m,"icon",&p.icon)}
fn strings(m:&mut DynamicMessage,f:&str,s:impl Iterator<Item=String>)->Result<()>{set(m,f,Value::List(s.map(Value::String).collect()))}
fn matcher(m:&mut DynamicMessage,p:&Parameter)->Result<()>{labels(m,p)?;set(m,"no_unset_description",Value::Bool(true))?;strings(m,"accepted_value_types",p.filters.keys().cloned())}
fn parameter(parent:&DynamicMessage,p:&Parameter)->Result<Value>{
 let mut wrapper=child(&parent.descriptor(),"parameters")?;
 let class=match p.kind.as_str(){"options"=>"options","boolean"=>"boolean","corporation_item_delivery"=>"corporation_item_delivery",_=>"matcher"};
 let mut m=child(&wrapper.descriptor(),class)?;set(&mut m,"key",Value::String(p.key.clone()))?;labels(&mut m,p)?;
 match class{
 "matcher"=>{set(&mut m,"type",Value::String(p.kind.clone()))?;set(&mut m,"optional",Value::Bool(p.optional))?;set(&mut m,"max_entries",Value::U32(p.max_entries))?;set(&mut m,"no_unset_description",Value::Bool(true))?;strings(&mut m,"accepted_value_types",p.filters.keys().cloned())?;},
 "options"=>{set(&mut m,"max_entries",Value::U32(p.max_entries))?;let options=p.options.iter().map(|(key,value)|{let mut o=child(&m.descriptor(),"options")?;set(&mut o,"key",Value::String(key.clone()))?;sequential(&mut o,"title",u64::try_from(value.title)?)?;sequential(&mut o,"description",u64::try_from(p.description)?)?;Ok(Value::Message(o))}).collect::<Result<_>>()?;set(&mut m,"options",Value::List(options))?;if let Some(default)=&p.default_option{set(&mut m,"default_option_key",Value::String(default.clone()))?;}},
 "boolean"=>{sequential(&mut m,"choice_label_id",u64::try_from(p.title)?)?;let (yes,no)=p.boolean_labels.ok_or_else(||anyhow::anyhow!("missing boolean labels"))?;for (field,title) in [("option_true",yes),("option_false",no)]{let mut o=child(&m.descriptor(),field)?;sequential(&mut o,"title_id",u64::try_from(title)?)?;sequential(&mut o,"description_id",u64::try_from(p.description)?)?;nested(&mut m,field,o)?;}set(&mut m,"default",Value::Bool(false))?;},
 "corporation_item_delivery"=>{let mut item=child(&m.descriptor(),"inventory_type")?;matcher(&mut item,&p.subparameters[0])?;nested(&mut m,"inventory_type",item)?;let mut location=child(&m.descriptor(),"delivery_location")?;matcher(&mut location,&p.subparameters[1])?;set(&mut location,"max_entries",Value::U32(p.subparameters[1].max_entries))?;nested(&mut m,"delivery_location",location)?;},_=>unreachable!(),
 }
 nested(&mut wrapper,class,m)?;Ok(Value::Message(wrapper))
}
pub(super) fn encode(parent:&DynamicMessage,d:&Definition)->Result<Value>{
 let mut wrapper=child(&parent.descriptor(),"definitions")?;let mut id=child(&wrapper.descriptor(),"id")?;set(&mut id,"name",Value::String(d.name.clone()))?;nested(&mut wrapper,"id",id)?;
 let mut m=child(&wrapper.descriptor(),"attributes")?;
 for(field,value)in[("title",Some(d.title)),("description",Some(d.description)),("progress_description",d.progress),("target_description",d.target),("reward_description",d.reward)]{if let Some(value)=value{sequential(&mut m,field,u64::try_from(value)?)?;}}
 icon(&mut m,"icon",&d.icon)?;
 let tags=d.content_tags.iter().map(|tag|{let mut t=child(&m.descriptor(),"content_tags")?;set(&mut t,"name",Value::String(tag.clone()))?;Ok(Value::Message(t))}).collect::<Result<_>>()?;set(&mut m,"content_tags",Value::List(tags))?;
 // Only SRP exposes a scalar, using the same retained exact bounds as the engine.
 if let Some((default,minimum,maximum))=d.scalar_bits{let mut v=child(&m.descriptor(),"contribution_multiplier")?;set(&mut v,"value",Value::F64(f64::from_bits(default)))?;set(&mut v,"minimum_value",Value::F64(f64::from_bits(minimum)))?;set(&mut v,"maximum_value",Value::F64(f64::from_bits(maximum)))?;representation(&mut v,d)?;nested(&mut m,"contribution_multiplier",v)?;}else{set(&mut m,"contribution_multiplier_disabled",Value::Bool(true))?;}
 for f in ["max_contributions_per_participant","max_progress_per_contribution"]{if d.limit_fields_enabled{let mut v=child(&m.descriptor(),f)?;set(&mut v,"no_default_value",Value::Bool(true))?;representation(&mut v,d)?;nested(&mut m,f,v)?;}else{set(&mut m,&format!("{f}_disabled"),Value::Bool(true))?;}}
 let parameters=d.parameters.iter().map(|p|parameter(&m,p)).collect::<Result<_>>()?;set(&mut m,"parameters",Value::List(parameters))?;nested(&mut wrapper,"attributes",m)?;Ok(Value::Message(wrapper))
}
fn representation(m:&mut DynamicMessage,d:&Definition)->Result<()>{let mut r=child(&m.descriptor(),"representation")?;icon(&mut r,"icon",&d.icon)?;sequential(&mut r,"title",u64::try_from(d.title)?)?;sequential(&mut r,"description",u64::try_from(d.description)?)?;sequential(&mut r,"unset_description",u64::try_from(d.unset_description)?)?;nested(m,"representation",r)}
