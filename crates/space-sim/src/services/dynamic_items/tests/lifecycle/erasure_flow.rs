//! Same-ID erasure retains independent nonzero hull condition and binding;
//! real paid repair then permits a fresh mutation of the restored source.
use super::*;
use infinity_core::consts::{CATEGORY_MODULE,dogma::ATTR_STRUCTURE_HP};

pub(super) async fn run() {
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();let sde=Arc::new(crate::sde::load(&db).await.unwrap());
    assert!(sde.types.get(MUTATOR_CLEAR_TYPE_ID).is_some(),"original clearing item is present in startup SDE");
    let mut choices:Vec<_>=sde.types.iter().filter_map(|ty| {
        let m=sde.dynamic_items.get(ty.type_id)?;if m.is_fusion(){return None;}
        m.mappings.iter().find_map(|(&source,&result)| {
            let data=sde.types.get(source)?;
            (data.category_id==Some(CATEGORY_MODULE) && data.attribute(ATTR_STRUCTURE_HP).is_some_and(|hp|hp>1.0) && infinity_economy::repair::computed_base_price(&sde,source)>1.0
                && sde.types.effects(result).iter().any(|e|MODULE_RACK_EFFECTS.iter().any(|(id,_)|*id==e.effect_id))).then_some((ty.type_id,source,result))
        })
    }).collect();choices.sort_unstable();let (mutator,source,result)=choices.into_iter().next().expect("priced repairable ordinary module mapping");
    let f=Fixture::selected(db,sde,mutator,source,result).await;
    let (mut c,_peer,mut rx)=client(&f).await;
    let eraser=transfers::insert(&f.db,MUTATOR_CLEAR_TYPE_ID,f.owner,f.station,FLAG_HANGAR,2).await.unwrap();soul_bound::bind(&f.db,eraser,f.owner).await.unwrap();
    let eraser_item=item(&f.db,&f.sde,eraser).await;let source_item=item(&f.db,&f.sde,f.source).await;let mutator_item=item(&f.db,&f.sde,f.mutator).await;
    let wallet=1_000_000_000.0;
    f.db.execute("UPDATE game.characters SET balance=$2::double precision WHERE character_id=$1",&[&f.owner,&wallet]).await.unwrap();
    let hull: f64=0.25;
    let data=f.sde.types.get(source).unwrap();let hp=data.attribute(ATTR_STRUCTURE_HP).unwrap();
    // The client rounds the number of HP to buy up, then the wallet rounds cents.
    let cost=infinity_economy::market::round2(hull.ceil()*infinity_economy::repair::computed_base_price(&f.sde,source)/hp*infinity_config::game().repair.cost_multiplier);
    assert!(cost>0.0 && cost<wallet);
    let after_payment=infinity_core::isk::IskAmount::from_isk(wallet).unwrap().checked_sub(infinity_core::isk::IskAmount::from_isk(cost).unwrap()).unwrap().client_isk(infinity_core::isk::personal_client_cap());
    let at=infinity_core::time::filetime_now();let latest=at+120*infinity_core::consts::FILETIME_SECOND;
    let dynamic_row=projected(&f.sde,CREATED,result,f.owner,f.station,FLAG_HANGAR,1,true);
    let restored_row=projected(&f.sde,CREATED,source,f.owner,f.station,FLAG_HANGAR,1,true);
    let final_row=projected(&f.sde,REMUTATED,result,f.owner,f.station,FLAG_HANGAR,1,true);
    let mutator_after=Item {quantity:2,..mutator_item.clone()};
    let mut repair_change=capture::typed(&Value::Tuple(vec![Value::List(vec![infinity_service::notifications::attribute_change_at(f.owner,Value::Int(CREATED),ATTR_HULL_DAMAGE,Value::Float(0.0),Value::Float(hull),at)])]));
    repair_change["items"][0]["items"][0]["items"][4]=json!({"type":"long","min":at,"max":latest});
    let repair_notifications=vec![capture::notice(&c,"OnAccountChange",capture::typed(&Value::Tuple(vec![Value::str("cash"),Value::Int(f.owner),Value::Float(after_payment)])),true),capture::notice(&c,"OnModuleAttributeChanges",repair_change,true)];
    let repair_expected=json!({"type":"rowset","class":"eve.common.script.sys.rowset.Rowset","header":["itemID","amountOfStructureToRepair","amountOfArmorToRepair","categoryID","typeID","actualCost"],
        "lines":[[capture::typed(&Value::Int(CREATED)),capture::typed(&Value::Float(hull)),capture::typed(&Value::Float(0.0)),capture::typed(&Value::Int(i64::from(CATEGORY_MODULE))),capture::typed(&Value::Int(i64::from(source))),capture::typed(&Value::Float(cost))]]});
    let plan=vec![
        ok(&c,"create","CreateDynamicItem",vec![Value::Int(f.mutator),Value::Int(f.source)],capture::typed(&Value::Int(CREATED)),creation_notices(&c,&[(source_item,1),(mutator_item,1)],&dynamic_row,false)),
        refuse(&c,"fitted_refused","EraseDynamicAttributes",vec![Value::Int(CREATED),Value::Int(eraser)],msg::INACCESSIBLE),
        ok(&c,"erase","EraseDynamicAttributes",vec![Value::Int(CREATED),Value::Int(eraser)],capture::typed(&Value::None),vec![consumed(&c,&eraser_item,1),change(&c,&restored_row,vec![(IX_TYPE_ID,Value::Int(i64::from(result)))]),bound(&c,CREATED),damaged(&c,CREATED)]),
        capture::step(&c,"repair","repairSvc","RepairItemsInStation",vec![Value::List(vec![Value::Int(CREATED)]),Value::Float(cost)],repair_expected,Json::Null,repair_notifications),
        ok(&c,"remutate","CreateDynamicItem",vec![Value::Int(f.mutator),Value::Int(CREATED)],capture::typed(&Value::Int(REMUTATED)),creation_notices(&c,&[(restored_row.clone(),1),(mutator_after,1)],&final_row,true)),
    ];
    let bounds=raw_bounds(&f.sde,mutator,&[]);let quantities=BTreeMap::from([(f.mutator,2),(eraser,2)]);let erased_quantities=BTreeMap::from([(f.mutator,2),(eraser,1)]);let final_quantities=BTreeMap::from([(f.mutator,1),(eraser,1)]);
    let states=vec![state("before",snapshot_expected(&dynamic_row,Some(false),json!(hull),json!(0.0),&quantities,Some(&bounds),None)),
        state("erased",snapshot_expected(&restored_row,None,json!(hull),json!(0.0),&erased_quantities,None,Some(f.owner))),
        state("remutated",snapshot_expected(&final_row,Some(false),json!(0.0),json!(0.0),&final_quantities,Some(&bounds),Some(f.owner)))];
    let checks=vec![same(json!(["before","item_id"]),json!(["erased","item_id"])),same(json!(["before","hull"]),json!(["erased","hull"])),
        different(json!(["before","type_id"]),json!(["erased","type_id"])),different(json!(["erased","item_id"]),json!(["remutated","item_id"])),
        delta(json!(["before","materials",eraser.to_string()]),json!(["erased","materials",eraser.to_string()]),-1)];
    let mut cap=Capture::freeze("erasure","services::dynamic_items::tests::lifecycle::erasure_lifecycle",plan,states,checks,json!({"created":capture::binding("create"),"remutated":capture::binding("remutate")}),vec![],json!({}));
    let outcome=crate::tests::catch_scenario(async {
        let id=call(&mut cap,&mut c,&mut rx,"create","CreateDynamicItem",vec![Value::Int(f.mutator),Value::Int(f.source)]).await.as_int().unwrap();cap.bind("created",id);
        // Independent module condition is an explicit fixture input, not the
        // disabled-mutation lifecycle. Erasure must not own or delete it.
        assert!(dogma::set_override(&f.db,id,ATTR_HULL_DAMAGE,hull).await.unwrap());
        let before=snapshot(&f.db,&f.sde,id,&[f.mutator,eraser]).await;cap.state("before",before.clone());
        move_fixture(&f,id,f.ship,FLAG_FITTING_FIRST).await;
        let unchanged=f.fingerprint().await;
        call(&mut cap,&mut c,&mut rx,"fitted_refused","EraseDynamicAttributes",vec![Value::Int(id),Value::Int(eraser)]).await;
        assert_eq!(f.fingerprint().await,unchanged);
        move_fixture(&f,id,f.station,FLAG_HANGAR).await;
        call(&mut cap,&mut c,&mut rx,"erase","EraseDynamicAttributes",vec![Value::Int(id),Value::Int(eraser)]).await;
        let erased=snapshot(&f.db,&f.sde,id,&[f.mutator,eraser]).await;
        for field in ["item_id","owner","location","flag","singleton","hull","life"] {assert_eq!(erased[field],before[field]);}
        assert_eq!(erased["type_id"],source);assert!(erased["modifiers"].is_null());assert_eq!(erased["bound"],f.owner);cap.state("erased",erased);
        let remaining:BTreeMap<_,_>=dogma::overrides(&f.db,id).await.unwrap().into_iter().map(|row|(row.attribute_id,row.value)).collect();
        assert_eq!(remaining,BTreeMap::from([(ATTR_HULL_DAMAGE,hull)]),"only independent condition survives erasure");
        let bind=Value::tuple([Value::Int(f.station),Value::Int(f.station),Value::Int(0)]);
        cap.request(&mut c,&mut rx,"repair","repairSvc","RepairItemsInStation",vec![Value::List(vec![Value::Int(id)]),Value::Float(cost)],Value::Dict(vec![]),Some(bind)).await;
        assert_eq!(infinity_economy::wallets::balance(&f.db,f.owner).await.unwrap().client_isk(infinity_core::isk::personal_client_cap()),after_payment);
        assert_eq!(dogma::overrides(&f.db,id).await.unwrap().iter().find(|r|r.attribute_id==ATTR_HULL_DAMAGE).unwrap().value,0.0);
        let new=call(&mut cap,&mut c,&mut rx,"remutate","CreateDynamicItem",vec![Value::Int(f.mutator),Value::Int(id)]).await.as_int().unwrap();cap.bind("remutated",new);
        let metadata=dynamic_items::get(&f.db,new).await.unwrap().unwrap();assert_eq!(metadata.source_item_id,id);assert_ne!(new,id);
        cap.state("remutated",snapshot(&f.db,&f.sde,new,&[f.mutator,eraser]).await);cap.finish();
    }).await;
    cleanup(&f,&c).await;if let Err(panic)=outcome {std::panic::resume_unwind(panic);}
}
