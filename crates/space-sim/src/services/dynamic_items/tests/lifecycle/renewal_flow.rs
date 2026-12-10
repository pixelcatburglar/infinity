//! Natural loss, InterBus re-keying, pristine refurbishment and guarded renewal.
//! Withdrawal alone uses the canonical explicit clock seam; no persisted flag,
//! deadline, status or service-life row is edited to manufacture this lifecycle.
use super::*;
use infinity_core::consts::{FILETIME_SECOND,FILETIME_DAY,NPC_CORP_INTERBUS,RECOVERY_ID_FIRST,RECOVERY_ID_LAST};
use infinity_storage::dao::repairable_ship as recovery;

fn sequential(value:Json)->Json {json!({"sequential":value})}
fn timestamp(lo:i64,hi:i64)->Json {
    json!({"seconds":{"range":[infinity_core::time::unix_seconds_from_filetime(lo),infinity_core::time::unix_seconds_from_filetime(hi)]},"nanos":{"range":[0,999_999_900]}})
}
fn proto(c:&Client,event:&str,class:&str,fields:Json,pilot:bool)->Json {capture::notice(c,event,capture::tuple(vec![json!({"type":"protobuf_text","class":class,"fields":fields})]),pilot)}
fn docked(mut value:Json,station:i64,ship:i64)->Json {value["stationid"]=json!(station);value["shipid"]=json!(ship);value["solarsystemid"]=Json::Null;value}
fn set_session(step:&mut Json,value:&Json) {step["session_before"]=value.clone();step["session_after"]=value.clone();for notice in step["notifications"].as_array_mut().unwrap() {notice["receiver_session"]=value.clone();}}

pub(super) async fn run() {
    crate::tests::init_config();
    let mut live=crate::services::drones::tests::fixture::Fixture::real_system().await;
    let (db,world,system,loss_ship)=(live.db.clone(),live.world.clone(),live.system,live.ship);
    let outcome=crate::tests::catch_scenario(Box::pin(async {
    let sde=live.sde.clone();let owner=live.owner;
    if !crate::lua::enabled() {let mut config=infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();config.lua.enabled=true;crate::services::tests::fixture::start_content_host(&config,&db,&sde,&live.world).await;}
    let mut choices:Vec<_>=sde.types.iter().filter_map(|ty| {
        let m=sde.dynamic_items.get(ty.type_id)?;if m.is_fusion() || m.renew_quantity<=0{return None;}
        m.mappings.iter().filter_map(|(&source,&result)| {
            let data=sde.types.get(result)?;let group=data.group_id?;let category=data.category_id?;
            if category!=infinity_core::consts::CATEGORY_MODULE || !sde.repairable_ship.enters_recovery(result,group,category) || sde.repairable_ship.unrepairable(category,group,result) || sde.repairable_ship.component(source).is_none() {return None;}
            let seconds=sde.repairable_ship.repair_seconds(result)?;
            Some((ty.type_id,source,result,seconds))
        }).min_by(|a,b|a.3.total_cmp(&b.3).then(a.1.cmp(&b.1)))
    }).collect();choices.sort_by(|a,b|a.3.total_cmp(&b.3).then(a.0.cmp(&b.0)).then(a.1.cmp(&b.1)));
    let (mutator,source,result,repair_seconds)=choices.into_iter().next().expect("ordinary dynamic result admitted to real recovery and refurbishment");
    let station=db.query_one("SELECT home_station_id FROM game.characters WHERE character_id=$1",&[&owner]).await.unwrap().get::<_,i64>("home_station_id");
    let source_id=creation::rookie_ship(&db,source,owner,loss_ship,FLAG_CARGO).await.unwrap();
    let mutator_id=transfers::insert(&db,mutator,owner,loss_ship,FLAG_CARGO,3).await.unwrap();
    let hull_type=live.world.ball(live.system,loss_ship).await.unwrap().type_id;
    let station_ship=creation::rookie_ship(&db,hull_type,owner,station,FLAG_HANGAR).await.unwrap();
    let f=Fixture {db:db.clone(),sde:sde.clone(),account:live.account,owner,station,ship:station_ship,mutator:mutator_id,source:source_id,mutator_type:mutator,source_type:source,result_type:result};
    let quantity=sde.dynamic_items.get(mutator).unwrap().renew_quantity;
    let renewal_material=transfers::insert(&db,mutator,owner,station,FLAG_HANGAR,quantity*2+1).await.unwrap();soul_bound::bind(&db,renewal_material,owner).await.unwrap();
    let component=sde.repairable_ship.component(source).unwrap();let restore=sde.repairable_ship.restore_per_component();let max_reduce=sde.repairable_ship.max_reduce();let max_life=sde.repairable_ship.max_life();
    let component_max=(max_reduce/restore).ceil() as i64;let component_count=component_max+1;
    let donor=transfers::insert(&db,component,owner,station,FLAG_HANGAR,component_count).await.unwrap();
    db.execute("UPDATE game.characters SET balance=1000000000000 WHERE character_id=$1",&[&owner]).await.unwrap();
    let (tx,mut rx)=tokio::sync::mpsc::unbounded_channel();live.world.register_pilot(owner,tx);
    live.client.session.apply(vec![("userid",Value::Int(live.account))]);
    let c=&live.client;let session=capture::session(c);let dock=docked(session.clone(),station,station_ship);
    let at=infinity_core::time::filetime_now();let latest=at+120*FILETIME_SECOND;
    let repair_ticks=infinity_core::time::filetime_ticks_from_ms(infinity_core::time::seconds_to_ms_f64(repair_seconds));
    let delivery_ticks=infinity_config::game().repairable_ship.delivery_seconds*FILETIME_SECOND;
    let clock=latest+repair_ticks+delivery_ticks;
    let source_item=item(&db,&sde,source_id).await;let mutator_item=item(&db,&sde,mutator_id).await;let material_item=item(&db,&sde,renewal_material).await;let donor_item=item(&db,&sde,donor).await;
    let created_row=projected(&sde,CREATED,result,owner,loss_ship,FLAG_CARGO,1,true);
    let withdrawn_row=projected(&sde,WITHDRAWN,result,owner,station,FLAG_HANGAR,1,true);
    let wanted=|group,member|Value::Dict(vec![(Value::Int(group),Value::List(vec![Value::Int(member)]))]);
    let materials=Value::Dict(vec![(Value::Int(renewal_material),Value::Int(quantity))]);
    let delivery=proto(c,"OnDeliveryStarted","DeliveryStarted",json!({"character":sequential(json!(owner)),"recovery_groups":[{"recovery_group":sequential(json!({"binding":"group"})),"repair_items":[{"item":sequential(json!({"binding":"member"})),"delivery_complete_time":timestamp(at+delivery_ticks,clock),"withdraw_expiry_time":timestamp(at+delivery_ticks+infinity_config::game().repairable_ship.withdrawal_retention_days*FILETIME_DAY,clock+infinity_config::game().repairable_ship.withdrawal_retention_days*FILETIME_DAY)}]}]}),false);
    let account=capture::notice(c,"OnAccountChange",capture::tuple(vec![capture::typed(&Value::str("cash")),capture::typed(&Value::Int(owner)),capture::node_range(0.0,1_000_000_000_000.0)]),true);
    let mut plan=vec![
        ok(c,"create","CreateDynamicItem",vec![Value::Int(mutator_id),Value::Int(source_id)],capture::typed(&Value::Int(CREATED)),creation_notices(c,&[(source_item,1),(mutator_item,1)],&created_row,false)),
        ok(c,"info_active","GetDynamicItemInfo",vec![Value::Int(CREATED)],info_expected(&f,CREATED,false,None,&[],0),vec![]),
        ok(c,"info_loss","GetDynamicItemInfo",vec![Value::Int(CREATED)],info_expected(&f,CREATED,true,None,&[],0),vec![]),
        capture::step(c,"purchase","repairableShipMgr","CallDeliveryPurchased",vec![wanted(GROUP,MEMBER)],capture::typed(&Value::None),Json::Null,vec![delivery.clone(),account]),
        capture::step(c,"too_early","repairableShipMgr","CallItemsWithdrawalRequested",vec![wanted(GROUP,MEMBER)],capture::typed(&Value::None),capture::error(notify_error(infinity_core::messages::repairable_ship::NOT_DELIVERED)),vec![]),
        refuse(c,"life_refused","RenewDynamicItem",vec![Value::Int(WITHDRAWN),materials.clone()],infinity_core::messages::repairable_ship::DAMAGED_OPERATION),
    ];
    let mut donation_notice=consumed(c,&donor_item,1);
    // Count remains a pre-action policy interval, never an observed golden.
    for field in donation_notice["args"]["items"][0]["fields"].as_array_mut().unwrap() {
        if field[0]=="quantity" || field[0]=="stacksize" {field[1]=json!({"type":"int","min":1,"max":component_count-1});}
    }
    let life_notice=capture::notice(c,"OnItemServiceLifeDamageChanged",capture::typed(&Value::Tuple(vec![Value::Dict(vec![(Value::Int(WITHDRAWN),Value::Float(0.0))])])),false);
    let mut refurbish=capture::step(c,"refurbish","repairableShipMgr","OnRefurbishment",vec![Value::List(vec![item_row(&withdrawn_row)]),Value::Dict(vec![(Value::Int(i64::from(component)),Value::Int(1))])],capture::typed(&Value::Dict(vec![(item_row(&withdrawn_row),Value::Float(0.0))])),Json::Null,vec![donation_notice,life_notice]);
    refurbish["args"]["items"][1]["items"][0][1]=json!({"type":"int","min":1,"max":component_max});
    plan.push(refurbish);
    plan.push(ok(c,"info_disabled","GetDynamicItemInfo",vec![Value::Int(WITHDRAWN)],info_expected(&f,WITHDRAWN,true,Some(0.125),&[],0),vec![]));
    plan.push(ok(c,"renew","RenewDynamicItem",vec![Value::Int(WITHDRAWN),materials.clone()],capture::typed(&Value::None),vec![consumed(c,&material_item,quantity),bound(c,WITHDRAWN),damaged(c,WITHDRAWN)]));
    plan.push(ok(c,"info_renewed","GetDynamicItemInfo",vec![Value::Int(WITHDRAWN)],info_expected(&f,WITHDRAWN,false,Some(0.125),&[],0),vec![]));
    plan.push(refuse(c,"repeat_active","RenewDynamicItem",vec![Value::Int(WITHDRAWN),materials.clone()],msg::ALREADY_ACTIVE));
    for step in &mut plan[5..] {set_session(step,&dock);}
    let withdraw_notice=proto(c,"OnItemsWithdrawn","ItemsWithdrawn",json!({"character":sequential(json!(owner)),"item_groups":[{"solar_system":sequential(json!(live.system)),"station":sequential(json!(station)),"ship_explosion_time":timestamp(at,latest),"recovery_group":sequential(json!({"binding":"group"})),"items":[{"id":sequential(json!({"binding":"member"})),"item_id":sequential(json!({"binding":"withdrawn"})),"item_type":sequential(json!(result))}]}]}),false);
    let withdrawal=json!({"id":"withdrawal","kind":"controlled-clock-business-withdrawal","service":"repairableShipMgr","method":"CallItemsWithdrawalRequested","args":capture::typed(&Value::Tuple(vec![wanted(GROUP,MEMBER)])),"kwargs":capture::typed(&Value::Dict(vec![])),"expected":capture::typed(&Value::None),"error":null,
        "inputs":{"clock_filetime":clock,"deadline_filetime":{"range":[at+delivery_ticks,clock-1]}},"session_before":session,"session_after":session,"notifications":[change(c,&withdrawn_row,vec![(IX_LOCATION_ID,Value::Int(0))]),withdraw_notice]});
    let recovery_item=|member:Json,id:Json,ty:i32,flag:i32,seconds:f64|json!({"id":sequential(member),"attributes":{"quantity":1,"item_type":sequential(json!(ty)),"item":sequential(id),"repair_complete_time":timestamp(at+infinity_core::time::filetime_ticks_from_ms(infinity_core::time::seconds_to_ms_f64(seconds)),latest+infinity_core::time::filetime_ticks_from_ms(infinity_core::time::seconds_to_ms_f64(seconds))),"item_flag":flag,"last_service_life":max_life}});
    let exploded=proto(c,"OnAddRecoveryGroup","ExplodedResponsed",json!({"character":sequential(json!(owner)),"recovery_group":{"id":sequential(json!({"binding":"group"})),"attributes":{"ship_type":sequential(json!(hull_type)),"solar_system":sequential(json!(live.system)),"station":sequential(json!(station)),"recovery_expiry_time":timestamp(at+infinity_config::game().repairable_ship.payment_retention_days*FILETIME_DAY,latest+infinity_config::game().repairable_ship.payment_retention_days*FILETIME_DAY),"ship_explosion_time":timestamp(at,latest),"ship":sequential(json!(loss_ship))},"recovery_items":[recovery_item(json!({"binding":"root_member"}),json!(loss_ship),hull_type,0,sde.repairable_ship.repair_seconds(hull_type).unwrap()),recovery_item(json!({"binding":"member"}),json!({"binding":"created"}),result,FLAG_FITTING_FIRST,repair_seconds)]}}),true);
    let life_args=capture::tuple(vec![json!({"type":"dict","items":[[capture::typed(&Value::Int(loss_ship)),capture::node_range(f64::MIN_POSITIVE,max_reduce)],[capture::typed(&Value::Int(CREATED)),capture::node_range(f64::MIN_POSITIVE,max_reduce)]]})]);
    let loss=json!({"id":"loss","session_before":session,"session_after":session,"notifications":[],"required_notifications":[damaged(c,CREATED),capture::notice(c,"OnItemServiceLifeDamageChanged",life_args,true),exploded]});
    let bounds=raw_bounds(&sde,mutator,&[]);let quantities=BTreeMap::from([(renewal_material,quantity*2+1),(donor,component_count)]);
    let mut escrow=created_row.clone();escrow.owner_id=NPC_CORP_INTERBUS;escrow.location_id=GROUP;escrow.flag_id=FLAG_FITTING_FIRST;
    let mut loss_expected=snapshot_expected(&escrow,Some(true),json!(0.0),json!({"range":[f64::MIN_POSITIVE,max_reduce]}),&quantities,Some(&bounds),None);loss_expected["group_id"]=json!({"binding":"group"});loss_expected["member_id"]=json!({"binding":"member"});
    let withdrawn_expected=snapshot_expected(&withdrawn_row,Some(true),json!(0.0),json!({"range":[f64::MIN_POSITIVE,max_reduce]}),&quantities,Some(&bounds),None);
    let mut refurbished_expected=snapshot_expected(&withdrawn_row,Some(true),json!(0.125),json!(0.0),&quantities,Some(&bounds),None);
    refurbished_expected["materials"][donor.to_string()]=json!({"range":[1,component_count-1]});
    let mut renewed_expected=refurbished_expected.clone();renewed_expected["disabled"]=json!(false);renewed_expected["bound"]=json!(owner);renewed_expected["materials"][renewal_material.to_string()]=json!(quantity+1);
    let disabled_bases:serde_json::Map<_,_>=bounds.keys().map(|&attr|(attr.to_string(),json!(base_attribute(sde.types.get(source),sde.dogma.attribute(attr),attr)))).collect();
    let states=vec![state("created",snapshot_expected(&created_row,Some(false),json!(0.0),json!(0.0),&quantities,Some(&bounds),None)),state("loss",loss_expected),state("root_recovery",json!({"member_id":{"binding":"root_member"}})),state("withdrawn",withdrawn_expected),state("refurbished",refurbished_expected),state("disabled_attributes",json!({"info":disabled_bases,"fit":disabled_bases,"hull":0.125})),state("renewed",renewed_expected.clone()),state("repeat",renewed_expected)];
    let checks=vec![different(json!(["created","item_id"]),json!(["withdrawn","item_id"])),same(json!(["created","modifiers"]),json!(["loss","modifiers"])),same(json!(["loss","modifiers"]),json!(["withdrawn","modifiers"])),same(json!(["withdrawn","modifiers"]),json!(["renewed","modifiers"])),same(json!(["refurbished","hull"]),json!(["renewed","hull"])),same(json!(["renewed"]),json!(["repeat"])),
        delta(json!(["refurbished","materials",renewal_material.to_string()]),json!(["renewed","materials",renewal_material.to_string()]),-quantity),json!({"op":"refurbish","damage":["withdrawn","life"],"materials_before":["withdrawn","materials",donor.to_string()],"materials_after":["refurbished","materials",donor.to_string()],"restore_per_component":restore})];
    let bindings=json!({"created":capture::binding("create"),"withdrawn":capture::state_binding("withdrawn","item_id",capture::ITEM_FIRST,i64::MAX),"group":capture::state_binding("loss","group_id",RECOVERY_ID_FIRST,RECOVERY_ID_LAST),"member":capture::state_binding("loss","member_id",RECOVERY_ID_FIRST,RECOVERY_ID_LAST),"root_member":capture::state_binding("root_recovery","member_id",RECOVERY_ID_FIRST,RECOVERY_ID_LAST)});
    let mut cap=Capture::freeze("renewal","services::dynamic_items::tests::lifecycle::renewal_lifecycle",plan,states,checks,bindings,vec![loss,withdrawal],json!({}));
        let id=call(&mut cap,&mut live.client,&mut rx,"create","CreateDynamicItem",vec![Value::Int(mutator_id),Value::Int(source_id)]).await.as_int().unwrap();cap.bind("created",id);
        cap.state("created",snapshot(&db,&sde,id,&[renewal_material,donor]).await);
        call(&mut cap,&mut live.client,&mut rx,"info_active","GetDynamicItemInfo",vec![Value::Int(id)]).await;
        move_fixture(&f,id,loss_ship,FLAG_FITTING_FIRST).await;
        let before=capture::session(&live.client);
        let generation=crate::space::targeting::next_generation();
        let facts=live.world.with(live.system,move |s|s.prepare_combat_source(loss_ship,None,None,Some(result),infinity_service::facts::FactOrigin::Natural,generation,1,1,|_|true)).await.unwrap().unwrap();
        let outcome=crate::services::combat::damage::apply_damage_guarded(&db,&live.world,live.system,loss_ship,[1e30;4],crate::services::combat::damage::DamageSource {facts:Some(facts),..Default::default()},false,|_|true).await.unwrap().unwrap();assert!(outcome.lethal);
        cap.action("loss",before,&mut live.client,&mut rx);
        let selection=recovery::list_owned(&db,owner).await.unwrap().into_iter().find(|s|s.group.shape.item.get()==loss_ship).unwrap();
        let member=selection.items.iter().find(|m|m.item.get()==id).unwrap();let root=selection.items.iter().find(|m|m.item.get()==loss_ship).unwrap();
        assert_eq!(selection.group.destination_station,station);cap.bind("group",selection.group.id.get());cap.bind("member",member.id.get());cap.bind("root_member",root.id.get());
        let mut lost=snapshot(&db,&sde,id,&[renewal_material,donor]).await;assert_eq!(lost["disabled"],true);lost["group_id"]=json!(selection.group.id.get());lost["member_id"]=json!(member.id.get());cap.state("loss",lost);cap.state("root_recovery",json!({"member_id":root.id.get()}));
        call(&mut cap,&mut live.client,&mut rx,"info_loss","GetDynamicItemInfo",vec![Value::Int(id)]).await;
        let requested=wanted(selection.group.id.get(),member.id.get());
        cap.call(&mut live.client,&mut rx,"purchase","repairableShipMgr","CallDeliveryPurchased",vec![requested.clone()]).await;
        cap.call(&mut live.client,&mut rx,"too_early","repairableShipMgr","CallItemsWithdrawalRequested",vec![requested.clone()]).await;
        let paid=recovery::get_member(&db,member.id).await.unwrap().unwrap();let deadline=paid.delivery_completed_at.unwrap();assert!(clock>=deadline && clock<paid.withdraw_expires_at.unwrap());
        cap.withdrawal(&mut live.client,&mut rx,vec![requested],clock,deadline).await;
        let withdrawn=recovery::get_member(&db,member.id).await.unwrap().unwrap().withdrawn_item.unwrap().get();cap.bind("withdrawn",withdrawn);assert_ne!(withdrawn,id);
        let after=snapshot(&db,&sde,withdrawn,&[renewal_material,donor]).await;assert_eq!(after["disabled"],true);let damage=after["life"].as_f64().unwrap();assert!(damage>0.0);cap.state("withdrawn",after);
        live.client.session.apply(vec![("stationid",Value::Int(station)),("shipid",Value::Int(station_ship)),("solarsystemid",Value::None)]);
        call(&mut cap,&mut live.client,&mut rx,"life_refused","RenewDynamicItem",vec![Value::Int(withdrawn),materials.clone()]).await;
        assert!(dogma::set_override(&db,withdrawn,ATTR_HULL_DAMAGE,0.125).await.unwrap());
        move_fixture(&f,withdrawn,station_ship,FLAG_FITTING_FIRST).await;
        let disabled_fit=crate::services::fit::Fit::load(&db,sde.clone(),owner,station_ship).await.unwrap();
        let fit_bases:BTreeMap<_,_>=bounds.keys().map(|&attr|(attr,disabled_fit.dogma.base(infinity_dogma::Key::Module(withdrawn),attr))).collect();
        for (&attr,&value) in &fit_bases {assert_eq!(value,base_attribute(sde.types.get(source),sde.dogma.attribute(attr),attr));}
        assert_eq!(disabled_fit.dogma.base(infinity_dogma::Key::Module(withdrawn),ATTR_HULL_DAMAGE),0.125);
        move_fixture(&f,withdrawn,station,FLAG_HANGAR).await;
        let count=(damage/restore).ceil() as i64;assert!((1..=component_max).contains(&count));
        let row=item_row(&item(&db,&sde,withdrawn).await);
        cap.call(&mut live.client,&mut rx,"refurbish","repairableShipMgr","OnRefurbishment",vec![Value::List(vec![row]),Value::Dict(vec![(Value::Int(i64::from(component)),Value::Int(count))])]).await;
        let refurbished=snapshot(&db,&sde,withdrawn,&[renewal_material,donor]).await;assert_eq!(refurbished["disabled"],true);assert_eq!(refurbished["life"],0.0);cap.state("refurbished",refurbished.clone());
        let disabled_info=call(&mut cap,&mut live.client,&mut rx,"info_disabled","GetDynamicItemInfo",vec![Value::Int(withdrawn)]).await;
        let Value::Dict(attributes)=infinity_service::values::value_field(&disabled_info,"attributes").unwrap() else {panic!("disabled info dictionary")};
        let info_bases:BTreeMap<_,_>=attributes.iter().filter_map(|(k,v)|{let attr=i32::try_from(k.as_int().unwrap()).unwrap();bounds.contains_key(&attr).then(||(attr,v.as_float().unwrap()))}).collect();
        assert_eq!(info_bases,fit_bases);cap.state("disabled_attributes",json!({"info":info_bases,"fit":fit_bases,"hull":0.125}));
        call(&mut cap,&mut live.client,&mut rx,"renew","RenewDynamicItem",vec![Value::Int(withdrawn),materials.clone()]).await;
        let renewed=snapshot(&db,&sde,withdrawn,&[renewal_material,donor]).await;assert_eq!(renewed["disabled"],false);assert_eq!(renewed["hull"],0.125);assert_eq!(renewed["bound"],owner);assert_eq!(renewed["modifiers"],refurbished["modifiers"]);cap.state("renewed",renewed.clone());
        call(&mut cap,&mut live.client,&mut rx,"info_renewed","GetDynamicItemInfo",vec![Value::Int(withdrawn)]).await;
        call(&mut cap,&mut live.client,&mut rx,"repeat_active","RenewDynamicItem",vec![Value::Int(withdrawn),materials]).await;
        let repeat=snapshot(&db,&sde,withdrawn,&[renewal_material,donor]).await;assert_eq!(repeat,renewed);cap.state("repeat",repeat);cap.finish();
    })).await;
    let _=crate::services::tests::fixture::cleanup_loss_debris(&db,loss_ship,Some((&world,system))).await;
    live.cleanup().await;if let Err(panic)=outcome {std::panic::resume_unwind(panic);}
}
