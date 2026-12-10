//! Full independent definition oracles from resident native metadata and the
//! authored input catalogue. Production encoders and responses are never used.
use super::*;
use infinity_sde::contribution_methods::{Method,Parameter};
const METHODS:[&str;22]=["CaptureFWComplex","CompleteGoal","DamageShip","DefendFWComplex","DeliverItem","EarnEverMarks","EarnLoyaltyPoints","HackContainer","HarvestGas","KillCapsuleer","KillNPC","Manual","ManufactureItem","MineOre","RemoteRepairArmor","RemoteRepairShields","SalvageWreck","ScanSignature","ShipInsurance","ShipLoss","SpaceJump","WarpScramble"];
fn icon(parent:&mut DynamicMessage,field:&str,name:&str){nested(parent,field,|value|put(value,"name",P::String(name.into())));}
fn strings(parent:&mut DynamicMessage,field:&str,values:impl Iterator<Item=String>){put(parent,field,P::List(values.map(P::String).collect()));}
fn labels(scene:&Scene,parent:&mut DynamicMessage,parameter:&Parameter){
    sequential(parent,"title",scene.gateway.world.sde().localization.message_for_label(&parameter.title).unwrap());
    sequential(parent,"description",scene.gateway.world.sde().localization.message_for_label(&parameter.info).unwrap());icon(parent,"icon",&parameter.icon);
}
fn matcher(scene:&Scene,parent:&mut DynamicMessage,parameter:&Parameter,authored:&Value){
    labels(scene,parent,parameter);put(parent,"no_unset_description",P::Bool(true));
    let types=authored["value_types"][&parameter.parameter_type].as_object().unwrap().keys().cloned();strings(parent,"accepted_value_types",types);
}
fn parameter(scene:&Scene,parameter:&Parameter,authored:&Value)->DynamicMessage{
    let mut wrapper=named("eve_public.freelance.contributionmethod.definition.Parameter");
    let boolean=matches!(parameter.parameter_key.as_str(),"cover_implants"|"conflict_type");
    let options=authored["options"].get(&parameter.parameter_key).and_then(Value::as_object);
    let class=if boolean{"boolean"}else if options.is_some(){"options"}else{"matcher"};
    nested(&mut wrapper,class,|value|{
        put(value,"key",P::String(parameter.parameter_key.clone()));labels(scene,value,parameter);
        match class{
            "matcher"=>{put(value,"type",P::String(parameter.parameter_type.clone()));put(value,"optional",P::Bool(parameter.is_required==0));put(value,"max_entries",P::U32(parameter.max_entries.unwrap_or(1)));put(value,"no_unset_description",P::Bool(true));strings(value,"accepted_value_types",authored["value_types"][&parameter.parameter_type].as_object().unwrap().keys().cloned());},
            "options"=>{
                put(value,"max_entries",P::U32(parameter.max_entries.unwrap_or(1)));
                let options=options.unwrap().iter().map(|(key,option)|{
                    let mut item=crate::gateway::message::child(&value.descriptor(),"options").unwrap();put(&mut item,"key",P::String(key.clone()));
                    sequential(&mut item,"title",scene.gateway.world.sde().localization.message_for_label(option["title"].as_str().unwrap()).unwrap());
                    sequential(&mut item,"description",scene.gateway.world.sde().localization.message_for_label(&parameter.info).unwrap());P::Message(item)
                }).collect();put(value,"options",P::List(options));put(value,"default_option_key",P::String(authored["default_options"][&parameter.parameter_key].as_str().unwrap().into()));
            },
            "boolean"=>{
                sequential(value,"choice_label_id",scene.gateway.world.sde().localization.message_for_label(&parameter.title).unwrap());
                for(field,label)in[("option_true","true"),("option_false","false")]{nested(value,field,|option|{
                    let path=authored["boolean_labels"][&parameter.parameter_key][label].as_str().unwrap();
                    sequential(option,"title_id",scene.gateway.world.sde().localization.message_for_label(path).unwrap());
                    sequential(option,"description_id",scene.gateway.world.sde().localization.message_for_label(&parameter.info).unwrap());
                });}put(value,"default",P::Bool(false));
            },_=>unreachable!(),
        }
    });wrapper
}
fn representation(scene:&Scene,value:&mut DynamicMessage,metadata:&Method,authored:&Value){nested(value,"representation",|representation|{icon(representation,"icon",&metadata.icon);sequential(representation,"title",metadata.title_id);sequential(representation,"description",metadata.description_id);sequential(representation,"unset_description",scene.gateway.world.sde().localization.message_for_label(authored["default_labels"]["unset"].as_str().unwrap()).unwrap());});}
fn attributes(scene:&Scene,metadata:&Method,authored:&Value)->DynamicMessage{
    let mut value=named("eve_public.freelance.contributionmethod.definition.Attributes");
    for(field,id,fallback)in[("title",Some(metadata.title_id),"target"),("description",Some(metadata.description_id),"target"),("progress_description",metadata.progress_description_id,"progress"),("target_description",metadata.target_value_description_id,"target"),("reward_description",metadata.rewarding_description_id,"reward")]{
        let id=id.unwrap_or_else(||scene.gateway.world.sde().localization.message_for_label(authored["default_labels"][fallback].as_str().unwrap()).unwrap());sequential(&mut value,field,id);
    }
    icon(&mut value,"icon",&metadata.icon);
    let tags=metadata.content_tags.iter().map(|tag|{let mut item=crate::gateway::message::child(&value.descriptor(),"content_tags").unwrap();put(&mut item,"name",P::String(tag.clone()));P::Message(item)}).collect();put(&mut value,"content_tags",P::List(tags));
    if metadata.key=="ShipInsurance"{nested(&mut value,"contribution_multiplier",|scalar|{put(scalar,"value",P::F64(1.0));put(scalar,"minimum_value",P::F64(0.1));put(scalar,"maximum_value",P::F64(2.0));representation(scene,scalar,metadata,authored);});}else{put(&mut value,"contribution_multiplier_disabled",P::Bool(true));}
    for field in["max_contributions_per_participant","max_progress_per_contribution"]{nested(&mut value,field,|limit|{put(limit,"no_default_value",P::Bool(true));representation(scene,limit,metadata,authored);});}
    let parameters=if metadata.key=="DeliverItem"{
        assert_eq!(metadata.parameters.len(),2);let item=&metadata.parameters[0];let location=&metadata.parameters[1];
        let mut wrapper=named("eve_public.freelance.contributionmethod.definition.Parameter");nested(&mut wrapper,"corporation_item_delivery",|delivery|{
            put(delivery,"key",P::String("delivery".into()));labels(scene,delivery,item);icon(delivery,"icon",&metadata.icon);
            nested(delivery,"inventory_type",|value|matcher(scene,value,item,authored));
            nested(delivery,"delivery_location",|value|{matcher(scene,value,location,authored);put(value,"max_entries",P::U32(location.max_entries.unwrap_or(1)));});
        });vec![P::Message(wrapper)]
    }else{metadata.parameters.iter().map(|p|P::Message(parameter(scene,p,authored))).collect()};put(&mut value,"parameters",P::List(parameters));value
}
pub(super) fn operations(scene:&Scene,at:i64)->Vec<Operation>{
    build(scene,at,false)
}
pub(super) fn retained_major_one(scene:&Scene,at:i64)->Operation{
    build(scene,at,true).pop().unwrap()
}
fn build(scene:&Scene,at:i64,retained_only:bool)->Vec<Operation>{
    let authored:Value=serde_json::from_slice(&std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("lua/content/freelance_projects/data/policy.json")).unwrap()).unwrap();
    assert_eq!(authored["skill_capacities"],json!([3,4,5,7,9,11]));
    let methods=authored["methods"].as_array().unwrap();assert_eq!(methods.len(),22);
    let mut definitions=Vec::new();
    for name in METHODS{
        let rows=methods.iter().filter(|row|row["name"]==name).collect::<Vec<_>>();assert_eq!(rows.len(),1);
        let published=!matches!(name,"CaptureFWComplex"|"DefendFWComplex"|"Manual");assert_eq!(rows[0]["published"],published);
        assert_eq!(rows[0]["refusal"].is_null(),published);assert_ne!(rows[0]["producer"].as_str().unwrap().is_empty(),true);
        let metadata=scene.gateway.world.sde().contribution_methods.get(name).unwrap();
        if published{definitions.push((name,attributes(scene,metadata,&authored)));}
    }
    assert_eq!(definitions.len(),19);
    let mut result=Vec::new();
    for (id,method,major,known,status)in[("latest","GetAllLatest",None,false,200),("latest-known","GetAllLatest",None,true,304),("within-major","GetAllLatestWithinMajor",Some(1),false,200),("within-known","GetAllLatestWithinMajor",Some(1),true,304),("missing-major","GetAllLatestWithinMajor",Some(99),false,404)]{
        if retained_only&&id!="within-major"{continue;}
        let mut request=named(&format!("{DEFINITION}{method}Request"));if let Some(major)=major{put(&mut request,"major",P::U32(major));}
        if known{nested(&mut request,"known_version",|version|put(version,"major",P::U32(1)));}else{put(&mut request,"no_known_version",P::Bool(true));}
        let mut payload=response(&request);let mut kwargs=json!({"known_version":if known{json!({"$version":{"major":1,"minor":0,"patch":0}})}else{Value::Null}});if let Some(major)=major{kwargs["major"]=json!(major);}
        let native=if major.is_some(){"get_latest_definitions_within_major"}else{"get_latest_definitions"};
        let expected=if status==200{
            nested(&mut payload,"version",|version|put(version,"major",P::U32(1)));
            let values=definitions.iter().map(|(name,attributes)|{let mut definition=crate::gateway::message::child(&payload.descriptor(),"definitions").unwrap();nested(&mut definition,"id",|id|put(id,"name",P::String((*name).into())));put(&mut definition,"attributes",P::Message(attributes.clone()));P::Message(definition)}).collect();put(&mut payload,"definitions",P::List(values));
            let version=payload.get_field_by_name("version").unwrap();json!({"version":projection(version.as_message().unwrap()),"definitions":definitions.iter().map(|(name,attributes)|json!({"name":name,"attributes":projection(attributes)})).collect::<Vec<_>>()})
        }else{json!({"exception":if status==304{"DefinitionsNotModified"}else{"DefinitionsNotFound"}})};
        let mut operation=ok(id,request,3,at,payload,client(native,kwargs,expected));operation.status=status;operation.status_message=match status{304=>"NOT_MODIFIED",404=>"NOT_FOUND",_=>""}.into();result.push(operation);
    }result
}
