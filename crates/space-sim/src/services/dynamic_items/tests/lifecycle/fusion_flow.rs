//! Fusion through dispatch: repeated slots, guarantee/meta refusal, each bound
//! participant, and the real fitting loader with skill-domain replacement.
use super::*;
use infinity_dogma::Key;
use infinity_core::consts::dogma::dynamic_items::ATTR_META_LEVEL;
use capture::{INPUT_BOUND,MUTATOR_BOUND};

pub(super) async fn run() {
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=Arc::new(crate::sde::load(&db).await.unwrap());
    let mut choices:Vec<_>=sde.types.iter().filter_map(|ty| {
        let m=sde.dynamic_items.get(ty.type_id)?;
        if !m.is_fusion() || m.can_ensure_good_attribute_count<=0 || m.input_item_meta_level_sum<=0 || m.good_mutator_skill_type_id.is_none() || m.bad_mutator_skill_type_id.is_none() {return None;}
        let valid=m.attributes.values().filter(|r|r.can_ensure_good && if r.high_is_good {r.min.max(r.max)>=1.0}else{r.min.min(r.max)<=1.0}).count();
        if valid < usize::try_from(m.can_ensure_good_attribute_count).unwrap() || !m.attributes.values().any(|r|r.can_ensure_good && !r.high_is_good && r.min.min(r.max)<1.0) {return None;}
        let input=m.input_item_types.iter().filter_map(|&id| {
            let data=sde.types.get(id)?;
            let dogma=sde.types.attributes(id).find_map(|(a,v)|(a==ATTR_META_LEVEL).then_some(v));
            let meta=dogma.unwrap_or(data.meta_level.unwrap_or(0) as f64);
            (meta*4.0>=m.input_item_meta_level_sum as f64).then_some((id,dogma,data.meta_level.unwrap_or(0),meta))
        }).min_by_key(|(id,_,_,_)|*id)?;
        m.mappings.iter().filter_map(|(&source,&result)| {
            let data=sde.types.get(result)?;
            (data.category_id==Some(infinity_core::consts::CATEGORY_MODULE) && sde.types.effects(result).iter().any(|e|MODULE_RACK_EFFECTS.iter().any(|(effect,_)|*effect==e.effect_id))).then_some((ty.type_id,source,result,input))
        }).min_by_key(|(_,source,_,_)|*source)
    }).collect();choices.sort_by_key(|c|(c.0,c.1));
    let (mutator,source,result,(input_type,dogma_meta,type_meta,_))=choices.into_iter().next().expect("loaded fusion mapping with low-good guarantee, repeatable meta input and skill policy");
    let f=Fixture::selected(db,sde,mutator,source,result).await;
    let (mut c,_peer,mut rx)=client(&f).await;
    let guarantees=guarantee(&f.sde,mutator);
    let rule=f.sde.dynamic_items.get(mutator).unwrap();
    for skill in [rule.good_mutator_skill_type_id.unwrap(),rule.bad_mutator_skill_type_id.unwrap()].into_iter().collect::<std::collections::BTreeSet<_>>() {
        let rank=f.sde.types.get(skill).unwrap().fit_attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT).unwrap();
        let points=infinity_social::skills::formulas::sp_for_level(rank,3);
        f.db.execute("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,3,$3)",&[&f.owner,&skill,&points]).await.unwrap();
    }
    let mut batches=vec![];
    for index in 0..3 {
        let source_id=if index==0 {f.source}else{creation::rookie_ship(&f.db,source,f.owner,f.station,FLAG_HANGAR).await.unwrap()};
        let mutator_id=if index==0 {f.mutator}else{transfers::insert(&f.db,mutator,f.owner,f.station,FLAG_HANGAR,3).await.unwrap()};
        let extra=transfers::insert(&f.db,input_type,f.owner,f.station,FLAG_HANGAR,6).await.unwrap();
        let bound_id=match index {0=>source_id,1=>mutator_id,_=>extra};
        soul_bound::bind(&f.db,bound_id,f.owner).await.unwrap();
        batches.push((item(&f.db,&f.sde,source_id).await,item(&f.db,&f.sde,mutator_id).await,item(&f.db,&f.sde,extra).await));
    }
    let ids=[CREATED,MUTATOR_BOUND,INPUT_BOUND];
    let names=["create_source_bound","create_mutator_bound","create_input_bound"];
    let args=|index:usize,ensured:Vec<Value>,slots:Vec<Value>|vec![Value::Int(batches[index].1.item_id),Value::Int(batches[index].0.item_id),Value::List(slots),Value::List(ensured)];
    let good:Vec<_>=guarantees.iter().map(|id|Value::Int(i64::from(*id))).collect();
    let repeated=|index:usize|vec![Value::Int(batches[index].2.item_id);4];
    let mut plan=vec![
        refuse(&c,"ordinary_rejects_fusion","CreateDynamicItem",vec![Value::Int(f.mutator),Value::Int(f.source)],msg::INCOMPATIBLE),
        refuse(&c,"guarantee_count_rejected","CreateRoguelikeDynamicItem",args(0,vec![],repeated(0)),msg::INCOMPATIBLE),
        refuse(&c,"meta_rejected","CreateRoguelikeDynamicItem",args(0,good.clone(),vec![]),msg::INCOMPATIBLE),
    ];
    let mut rules=serde_json::Map::new();
    for index in 0..3 {
        let output=projected(&f.sde,ids[index],result,f.owner,f.station,FLAG_HANGAR,1,true);
        plan.push(ok(&c,names[index],"CreateRoguelikeDynamicItem",args(index,good.clone(),repeated(index)),capture::typed(&Value::Int(ids[index])),creation_notices(&c,&[(batches[index].0.clone(),1),(batches[index].1.clone(),1),(batches[index].2.clone(),4)],&output,true)));
        rules.insert(names[index].into(),json!({"can_ensure_good_attribute_count":rule.can_ensure_good_attribute_count,"input_item_meta_level_sum":rule.input_item_meta_level_sum,
            "slots":(0..4).map(|_|json!({"item_id":batches[index].2.item_id,"type_id":input_type,"dogma_meta_level":dogma_meta,"type_meta_level":type_meta})).collect::<Vec<_>>(),
            "attributes":rule.attributes.iter().map(|(&id,r)|json!({"attribute_id":id,"min":r.min,"max":r.max,"high_is_good":r.high_is_good,"can_ensure_good":r.can_ensure_good})).collect::<Vec<_>>(),
            "raw_paths":rule.attributes.keys().map(|id|(id.to_string(),json!([if index==0 {"created"}else if index==1 {"mutator_bound"}else{"input_bound"},"modifiers",id.to_string()]))).collect::<serde_json::Map<_,_>>()}));
    }
    plan.push(ok(&c,"info","GetDynamicItemInfo",vec![Value::Int(CREATED)],info_expected(&f,CREATED,false,None,&guarantees,3),vec![]));
    let mut checks=vec![];
    let (good_bonus,bad_bonus)=bonuses(&f.sde,mutator);
    for (&id,r) in &rule.attributes {
        let base=base_attribute(f.sde.types.get(source),f.sde.dogma.attribute(id),id);
        checks.push(json!({"op":"effective","raw":["created","modifiers",id.to_string()],"info":["attributes","info",id.to_string()],"fit":["attributes","fit",id.to_string()],"base":base,"high_is_good":r.high_is_good,"good_level":3,"bad_level":3,"good_bonus":good_bonus,"bad_bonus":bad_bonus,"disabled":false}));
    }
    for (index,(_,mutator_item,extra)) in batches.iter().enumerate() {
        let target=if index==0 {"created"}else if index==1 {"mutator_bound"}else{"input_bound"};
        checks.push(delta(json!(["before","materials",extra.item_id.to_string()]),json!([target,"materials",extra.item_id.to_string()]),-4));
        checks.push(delta(json!(["before","materials",mutator_item.item_id.to_string()]),json!([target,"materials",mutator_item.item_id.to_string()]),-1));
    }
    let material_ids:Vec<_>=batches.iter().flat_map(|(_,m,e)|[m.item_id,e.item_id]).collect();
    let before=snapshot(&f.db,&f.sde,f.source,&material_ids).await;
    let bounds=raw_bounds(&f.sde,mutator,&guarantees);
    let mut quantities:BTreeMap<_,_>=batches.iter().flat_map(|(_,m,e)|[(m.item_id,3),(e.item_id,6)]).collect();
    let mut states=vec![state("before",snapshot_expected(&batches[0].0,None,json!(0.0),json!(0.0),&quantities,None,Some(f.owner)))];
    for index in 0..3 {
        quantities.insert(batches[index].1.item_id,2);quantities.insert(batches[index].2.item_id,2);
        let name=if index==0 {"created"}else if index==1 {"mutator_bound"}else{"input_bound"};
        let row=projected(&f.sde,ids[index],result,f.owner,f.station,FLAG_HANGAR,1,true);
        states.push(state(name,snapshot_expected(&row,Some(false),json!(0.0),json!(0.0),&quantities,Some(&bounds),Some(f.owner))));
    }
    let effective_ranges:serde_json::Map<_,_>=bounds.iter().map(|(&attr,&(lo,hi))| {
        let base=base_attribute(f.sde.types.get(source),f.sde.dogma.attribute(attr),attr);
        let (a,b)=(base*factor(&f.sde,mutator,attr,lo,3),base*factor(&f.sde,mutator,attr,hi,3));
        (attr.to_string(),json!({"range":[a.min(b),a.max(b)]}))
    }).collect();
    states.push(state("attributes",json!({"info":effective_ranges,"fit":effective_ranges})));
    let bindings=json!({"created":capture::binding(names[0]),"mutator_bound":capture::binding(names[1]),"input_bound":capture::binding(names[2])});
    let mut cap=Capture::freeze("fusion","services::dynamic_items::tests::lifecycle::fusion_lifecycle",plan,states,checks,bindings,vec![],Json::Object(rules));
    let outcome=crate::tests::catch_scenario(async {
        cap.state("before",before);
        let original=f.fingerprint().await;
        call(&mut cap,&mut c,&mut rx,"ordinary_rejects_fusion","CreateDynamicItem",vec![Value::Int(f.mutator),Value::Int(f.source)]).await;
        call(&mut cap,&mut c,&mut rx,"guarantee_count_rejected","CreateRoguelikeDynamicItem",args(0,vec![],repeated(0))).await;
        call(&mut cap,&mut c,&mut rx,"meta_rejected","CreateRoguelikeDynamicItem",args(0,good.clone(),vec![])).await;
        assert_eq!(f.fingerprint().await,original,"all refusals preserve money/items/factors");
        let mut created=vec![];
        for index in 0..3 {
            let id=call(&mut cap,&mut c,&mut rx,names[index],"CreateRoguelikeDynamicItem",args(index,good.clone(),repeated(index))).await.as_int().unwrap();
            let name=if index==0 {"created"}else if index==1 {"mutator_bound"}else{"input_bound"};cap.bind(name,id);
            let observed=snapshot(&f.db,&f.sde,id,&material_ids).await;
            assert_eq!(observed["bound"],f.owner);assert_eq!(observed["materials"][batches[index].2.item_id.to_string()],2);assert_eq!(observed["materials"][batches[index].1.item_id.to_string()],2);
            let metadata=dynamic_items::get(&f.db,id).await.unwrap().unwrap();
            for (&attr,&raw) in &metadata.modifiers {let (lo,hi)=raw_bounds(&f.sde,mutator,&guarantees)[&attr];assert!((lo..=hi).contains(&raw));}
            cap.state(name,observed);created.push(id);
        }
        let id=created[0];
        let info=call(&mut cap,&mut c,&mut rx,"info","GetDynamicItemInfo",vec![Value::Int(id)]).await;
        let Value::Dict(attributes)=infinity_service::values::value_field(&info,"attributes").unwrap() else {panic!("attributes dictionary")};
        let info_values:BTreeMap<_,_>=attributes.iter().filter_map(|(k,v)| {let id=i32::try_from(k.as_int().unwrap()).unwrap();rule.attributes.contains_key(&id).then(||(id,v.as_float().unwrap()))}).collect();
        // The established fitting fixture uses the same guarded one-off move
        // transaction as inventory. It does not manufacture mutation/life state.
        let flag=MODULE_RACK_EFFECTS.iter().find(|(effect,_)|f.sde.types.effects(result).iter().any(|e|e.effect_id==*effect)).unwrap().1;
        move_fixture(&f,id,f.ship,flag).await;
        let mut fit=crate::services::fit::Fit::load(&f.db,f.sde.clone(),f.owner,f.ship).await.unwrap();
        let mut fit_values=BTreeMap::new();let metadata=dynamic_items::get(&f.db,id).await.unwrap().unwrap();
        for (&attr,&raw) in &metadata.modifiers {
            let base=base_attribute(f.sde.types.get(source),f.sde.dogma.attribute(attr),attr);let expected=base*factor(&f.sde,mutator,attr,raw,3);
            let actual=fit.dogma.base(Key::Module(id),attr);assert!((actual-expected).abs()<=expected.abs().max(1.0)*1e-9);assert!((info_values[&attr]-expected).abs()<=expected.abs().max(1.0)*1e-9);fit_values.insert(attr,actual);
        }
        let mut inputs=fit.character_inputs();for skill in &mut inputs.trained {skill.level=0;skill.skill_points=0;}fit.apply_character_inputs(&inputs);
        let unpiloted=crate::services::fit::Fit::load_unpiloted(&f.db,f.sde.clone(),f.ship).await.unwrap();
        for (&attr,&raw) in &metadata.modifiers {let expected=base_attribute(f.sde.types.get(source),f.sde.dogma.attribute(attr),attr)*raw;assert!((fit.dogma.base(Key::Module(id),attr)-expected).abs()<=expected.abs().max(1.0)*1e-9);assert!((unpiloted.dogma.base(Key::Module(id),attr)-expected).abs()<=expected.abs().max(1.0)*1e-9);}
        assert_eq!(dynamic_items::get(&f.db,id).await.unwrap().unwrap().modifiers,metadata.modifiers);
        cap.state("attributes",json!({"info":info_values,"fit":fit_values}));cap.finish();
    }).await;
    cleanup(&f,&c).await;
    if let Err(panic)=outcome {std::panic::resume_unwind(panic);}
}
