//! Freelance configuration normalization into the one project predicate grammar.
//! Validates authored parameter class/presence and exact IDs before any domain lock.
//! The shared Lua matcher, not this adapter, evaluates facts against predicates.
use anyhow::{Context,Result,ensure};
use std::collections::BTreeSet;
use super::{Definitions,model::*};
use crate::lua::content::corporation_projects::model::{Filter,MethodConfig,Predicate};
fn matcher(entries:&[MatcherEntry],p:&Parameter,required:bool)->Result<Predicate>{
 let mut count=0usize;let mut alternatives=Vec::new();let mut types=BTreeSet::new();
 for entry in entries{ensure!(types.insert(&entry.value_type),"duplicate matcher value type");let filter=*p.filters.get(&entry.value_type).context("unsupported matcher value type")?;
 let mut seen=BTreeSet::new();for value in &entry.values{let value:i64=value.parse().context("invalid matcher identifier")?;ensure!(value>=0&&seen.insert(value),"invalid matcher identifier");count+=1;alternatives.push(Predicate::Equal(filter,value));}}
 ensure!(count<=p.max_entries as usize&&(!required||count>0),"parameter cardinality exceeded");
 Ok(if count==0{Predicate::Any(true)}else{Predicate::OneOf(alternatives)})
}
pub(super) fn configuration(c:&Configuration,d:&Definitions)->Result<MethodConfig>{
 ensure!(c.version==Some(d.version),"outdated contribution definition");let name=c.method.as_ref().context("missing contribution method")?;
 let definition=d.methods.iter().find(|m|&m.name==name).context("unknown contribution method")?;ensure!(definition.published,"unpublished contribution method");
 let mut keys=BTreeSet::new();let mut predicates=Vec::new();let mut include_implants=false;
 for p in &c.parameters{ensure!(keys.insert(&p.key),"duplicate parameter");let spec=definition.parameters.iter().find(|v|v.key==p.key).context("unknown parameter")?;
 let predicate=match (spec.kind.as_str(),p.value.as_ref()){
 ("boolean",Some(ParameterValue::Boolean(v)))=>match p.key.as_str(){"cover_implants"=>{include_implants=*v;Predicate::Any(true)},"conflict_type"=>if *v{Predicate::Equal(Filter::Conflict,1)}else{Predicate::Any(true)},_=>anyhow::bail!("unknown boolean parameter")},
 ("options",Some(ParameterValue::Options(values)))=>{ensure!(values.len()<=spec.max_entries as usize&&(!values.is_empty()||spec.optional),"invalid option count");let filter=if p.key=="owner"{Filter::OwnerKind}else{Filter::HackKind};let mut alternatives=Vec::new();let mut seen=BTreeSet::new();for v in values{ensure!(seen.insert(v),"duplicate option");let option=spec.options.get(v).context("unknown option")?;alternatives.push(match option.value{Some(value)=>Predicate::Equal(filter,value),None=>Predicate::Any(true)});}if alternatives.is_empty(){Predicate::Any(true)}else{Predicate::OneOf(alternatives)}},
 ("corporation_item_delivery",Some(ParameterValue::Delivery{item_type,locations}))=>{ensure!(spec.subparameters.len()==2,"invalid delivery definition");Predicate::All(vec![matcher(item_type,&spec.subparameters[0],true)?,matcher(locations,&spec.subparameters[1],true)?])},
 (_,Some(ParameterValue::Matcher(entries))) if !spec.filters.is_empty()=>matcher(entries,spec,!spec.optional)?,
 _=>anyhow::bail!("parameter class or presence mismatch"),
 };predicates.push(predicate);
 }
 ensure!(definition.parameters.iter().all(|p|p.optional||keys.contains(&p.key)),"missing required parameter");
 Ok(MethodConfig{method:definition.engine_method,wire_field:definition.name.clone(),predicate:Predicate::All(predicates),include_implants,wire:c.wire.clone()})
}
