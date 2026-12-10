//! Real docked crate controller flow with an independently frozen native-consumer oracle.
//! Shared journal capture owns encoding and receipts; this module only plans calls,
//! asserts inventory/skills/insurance state and feeds actual committed notifications.
use super::{choice_fixture::{Scene, invoke, quantity}, *};
use crate::services::tests::journal::{Capture, AUTO_COMPRESSION_CRATES, plan_call, scalar};
use infinity_core::consts::{FLAG_HANGAR, FLAG_CARGO, IX_LOCATION_ID, IX_STACK_SIZE, FILETIME_MINUTE};
use infinity_service::call::RequestKey;
use serde_json::{json, Value as Json};

const CRATE: i32 = 53532;
const FIT: i32 = 18;
const BUNDLE: i32 = 38;
const SHIP: i32 = 16240;
const GUN: i32 = 10678;
const AMMO: i32 = 230;
const TARGETS: [(i32, i32); 5] = [(3300, 3), (3301, 3), (3327, 3), (3328, 3), (33093, 1)];
fn none() -> Json { json!({"type":"none"}) }
fn tuple(items: Vec<Json>) -> Json { json!({"type":"tuple","items":items}) }
fn list(items: Vec<Json>) -> Json { json!({"type":"list","items":items}) }
fn int(value: i64) -> Json { scalar("int", json!(value)) }
fn text(value: &str) -> Json { scalar("text", json!(value)) }
fn dictionary(items: Vec<Json>) -> Json { json!({"type":"dict","items":items}) }
fn fitting_info() -> Value { Value::tuple([Value::str("UI/Common/Ship"), Value::str("res:/UI/Texture/Icons/73_16_50.png"), Value::Int(i64::from(SHIP)), Value::str("Platinum")]) }
fn bundle_info() -> Value { Value::tuple([Value::str("UI/CharacterSheet/CharacterSheetWindow/SkillTabs/Skills"), Value::str("res:/UI/Texture/icons/50_64_11.png")]) }
fn plan(records: &mut Vec<Json>, id: &str, f: &Scene, service: &str, method: &str, args: Json, expected: Json, request: Option<RequestKey>) {
    let start = records.len();
    plan_call(records, id, f.actor.character, service, method, args, expected);
    if let Some(key) = request {
        for row in &mut records[start..] {
            row["request_session_id"] = json!(key.session_id);
            row["request_call_id"] = json!(key.call_id);
        }
    }
}
fn notice(records: &mut Vec<Json>, id: &str, owner: i64, name: &str, expected: Json) {
    records.push(json!({"id":id,"kind":"notification","stream":owner.to_string(),"service":name,"expected":expected}));
}
fn item_notice(owner: i64, ty: i32, flag: i32, count: i64, location: Option<i64>, item: Option<i64>, old: (i64, i64)) -> Json {
    let mut fields = vec![json!(["typeID",int(i64::from(ty))]),json!(["ownerID",int(owner)]),json!(["flagID",int(i64::from(flag))]),json!(["quantity",int(count)])];
    if let Some(location) = location { fields.push(json!(["locationID",int(location)])); }
    if let Some(item) = item { fields.push(json!(["itemID",int(item)])); }
    tuple(vec![json!({"type":"item-row","fields":fields}), dictionary(vec![json!([int(old.0), int(old.1)])]), none()])
}
async fn call(capture: &mut Capture, f: &mut Scene, id: &str, service: &str, method: &str, args: &[Value], request: Option<RequestKey>) -> CallResult {
    // The bound skill service uses its real dispatch identity; no fake client state is installed.
    let binding = (service == "skillHandler").then_some(Value::None);
    capture.call_with_request(&mut f.client,id,service,method,args,binding.as_ref(),request).await
}
async fn cleanup(f: Scene) {
    for contract in infinity_storage::dao::insurance::contracts(&f.db,f.actor.character,0).await.unwrap() {
        infinity_storage::dao::insurance::uninsure(&f.db,contract.ship_id,f.actor.character).await.unwrap();
    }
    f.db.execute("DELETE FROM game.crate_special_claims WHERE character_id=$1", &[&f.actor.character]).await.unwrap();
    f.db.execute("DELETE FROM game.crate_special_rewards WHERE character_id=$1", &[&f.actor.character]).await.unwrap();
    f.clean().await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn fitted_ship_and_skill_bundle_claims_are_atomic() {
    let mut f = Scene::new().await;
    let source = f.gm(CRATE, 2).await;
    for command in ["/giveskill me 3300 4", "/giveskill me 3301 1"] {
        invoke(&mut f.client,"slash","SlashCmd",&[Value::str(command)],None,None).await.unwrap();
    }
    let queue = Value::Dict((0..3).map(|position| (Value::Int(position), Value::tuple([Value::Int(3301),Value::Int(position+2)]))).collect());
    let kwargs = Value::dict([("activate",Value::Bool(false))]);
    crate::services::dispatch(&mut f.client,&Call { request:None, service:"skillHandler", method:"SaveNewQueue", args:&[queue], kwargs:&kwargs, bound:true, bind_params:None }).await.unwrap();
    let before = infinity_storage::dao::skills::training::current(&f.db,f.actor.character).await.unwrap();
    f.clear_notifications();
    let open = f.key(800);
    let fit_claim = f.key(801);
    let skill_claim = f.key(802);
    let now = infinity_core::time::filetime_now();
    let timestamp = json!({"type":"int","min":now,"max":now+10*FILETIME_MINUTE});
    let mut records = Vec::new();
    plan(&mut records,"fit-info",&f,"ship","GetShipFittingInfo",json!([FIT]),tuple(vec![text("UI/Common/Ship"),text("res:/UI/Texture/Icons/73_16_50.png"),int(i64::from(SHIP)),text("Platinum")]),None);
    plan(&mut records,"skill-info",&f,"skillHandler","GetSkillBundleInfo",json!([BUNDLE]),tuple(vec![text("UI/CharacterSheet/CharacterSheetWindow/SkillTabs/Skills"),text("res:/UI/Texture/icons/50_64_11.png")]),None);
    for (id, method, arg) in [("peek-type","PeekInsideCrate",i64::from(CRATE)),("peek-item","PeekInsideFixedCrate",source)] {
        plan(&mut records,id,&f,"crateService",method,json!([arg]),list(vec![]),None);
    }
    plan(&mut records,"location",&f,"crateService","GetCrateLocation",json!([source]),tuple(vec![int(f.station),int(i64::from(FLAG_HANGAR))]),None);
    plan(&mut records,"open",&f,"crateService","OpenCrate",json!([source]),list(vec![]),Some(open));
    notice(&mut records,"source-change",f.actor.character,"OnItemChange",item_notice(f.actor.character,CRATE,FLAG_HANGAR,1,Some(f.station),Some(source),(IX_STACK_SIZE,2)));
    plan(&mut records,"fitting",&f,"crateService","ClaimFitting",json!([source,FIT]),none(),Some(fit_claim));
    notice(&mut records,"ship",f.actor.character,"OnItemChange",item_notice(f.actor.character,SHIP,FLAG_HANGAR,-1,Some(f.station),None,(IX_LOCATION_ID,0)));
    for slot in 0..8 {
        notice(&mut records,&format!("module-{slot}"),f.actor.character,"OnItemChange",item_notice(f.actor.character,GUN,27+slot,-1,None,None,(IX_LOCATION_ID,0)));
    }
    notice(&mut records,"ammo",f.actor.character,"OnItemChange",item_notice(f.actor.character,AMMO,FLAG_CARGO,2000,None,None,(IX_LOCATION_ID,0)));
    notice(&mut records,"insured",f.actor.character,"OnShipInsured",tuple(vec![]));
    plan(&mut records,"skills",&f,"crateService","ClaimSkillBundle",json!([source,BUNDLE]),none(),Some(skill_claim));
    let mut expected_skills = Vec::new();
    for (ty, target) in TARGETS {
        let rank = infinity_social::skills::training::skill_type(&f.client.sde,ty).rank;
        let points = infinity_social::skills::formulas::sp_for_level(rank,i64::from(target));
        if before.iter().find(|skill|skill.type_id==ty).is_none_or(|skill|skill.level<target || skill.skill_points<points) {
            let entry = json!({"type":"skill-entry","fields":[["typeID",int(i64::from(ty))],["trainedSkillLevel",int(i64::from(target))],["trainedSkillPoints",int(points)],["skillRank",scalar("float",json!(rank))],["virtualSkillLevel",none()],["timeStamp",timestamp.clone()]]});
            expected_skills.push(json!([int(i64::from(ty)),entry]));
        }
    }
    notice(&mut records,"skill-change",f.actor.character,"OnServerSkillsChanged",tuple(vec![dictionary(expected_skills),none(),timestamp]));
    let remaining_queue = json!({"type":"keyval","fields":[["queuePosition",int(0)],["trainingTypeID",int(3301)],["trainingToLevel",int(4)],["trainingStartTime",none()],["trainingEndTime",none()]]});
    notice(&mut records,"queue-change",f.actor.character,"OnNewSkillQueueSaved",tuple(vec![list(vec![remaining_queue])]));
    // Frozen before the first topic action; fixtures and SDE, never replies, determine expectations.
    let mut capture = Capture::freeze(AUTO_COMPRESSION_CRATES,"fitted-skill-rewards","services::crates::tests::special_rewards::fitted_ship_and_skill_bundle_claims_are_atomic",records);
    assert_eq!(call(&mut capture,&mut f,"fit-info","ship","GetShipFittingInfo",&[Value::Int(i64::from(FIT))],None).await.unwrap(),fitting_info());
    // No bind_params is needed by the bound service when bound=true; freeze the explicit None binding.
    assert_eq!(call(&mut capture,&mut f,"skill-info","skillHandler","GetSkillBundleInfo",&[Value::Int(i64::from(BUNDLE))],None).await.unwrap(),bundle_info());
    for (id,method,arg) in [("peek-type","PeekInsideCrate",i64::from(CRATE)),("peek-item","PeekInsideFixedCrate",source)] {
        assert_eq!(call(&mut capture,&mut f,id,"crateService",method,&[Value::Int(arg)],None).await.unwrap(),Value::list([]));
    }
    assert_eq!(call(&mut capture,&mut f,"location","crateService","GetCrateLocation",&[Value::Int(source)],None).await.unwrap(),Value::tuple([Value::Int(f.station),Value::Int(i64::from(FLAG_HANGAR))]));
    assert_eq!(call(&mut capture,&mut f,"open","crateService","OpenCrate",&[Value::Int(source)],Some(open)).await.unwrap(),Value::list([]));
    let notices = f.notifications();
    let source_notices: Vec<_> = notices.iter().filter(|(name,_)|name=="OnItemChange").collect();
    assert_eq!(source_notices.len(),1);
    capture.notification("source-change",f.actor.character,"OnItemChange",&source_notices[0].1);
    assert_eq!(quantity(&f.db,source).await,1);
    f.clear_notifications();
    assert_eq!(call(&mut capture,&mut f,"fitting","crateService","ClaimFitting",&[Value::Int(source),Value::Int(i64::from(FIT))],Some(fit_claim)).await.unwrap(),Value::None);
    let notices = f.notifications();
    let items: Vec<_> = notices.iter().filter(|(name,_)|name=="OnItemChange").collect();
    assert_eq!(items.len(),10);
    for (index,(name,args)) in items.into_iter().enumerate() {
        assert_eq!(args.len(),3);
        let id = if index==0 { "ship".to_owned() } else if index==9 { "ammo".to_owned() } else { format!("module-{}",index-1) };
        capture.notification(&id,f.actor.character,name,args);
    }
    let insured = notices.iter().find(|(name,_)|name=="OnShipInsured").unwrap();
    capture.notification("insured",f.actor.character,&insured.0,&insured.1);
    let assets = load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap();
    let hull = assets.iter().find(|item|item.type_id==SHIP).unwrap();
    assert!(hull.singleton);
    assert_eq!((hull.location_id,hull.flag_id),(f.station,FLAG_HANGAR));
    let hull_id = hull.item_id;
    let children: Vec<_> = assets.iter().filter(|item|item.location_id==hull_id).collect();
    assert_eq!(children.len(),9);
    assert_eq!(children.iter().filter(|item|item.type_id==GUN && item.singleton && (27..=34).contains(&item.flag_id)).count(),8);
    assert!(children.iter().any(|item|item.type_id==AMMO && item.flag_id==FLAG_CARGO && item.quantity==2000 && !item.singleton));
    assert_eq!(infinity_storage::dao::insurance::contract(&f.db,hull_id).await.unwrap().unwrap().fraction,1.0);
    f.ids.extend(std::iter::once(hull_id).chain(children.iter().map(|item|item.item_id)));
    f.clear_notifications();
    assert_eq!(call(&mut capture,&mut f,"skills","crateService","ClaimSkillBundle",&[Value::Int(source),Value::Int(i64::from(BUNDLE))],Some(skill_claim)).await.unwrap(),Value::None);
    let notices = f.notifications();
    for (id,name) in [("skill-change","OnServerSkillsChanged"),("queue-change","OnNewSkillQueueSaved")] {
        let matching: Vec<_> = notices.iter().filter(|(event,_)|event==name).collect();
        assert_eq!(matching.len(),1);
        capture.notification(id,f.actor.character,name,&matching[0].1);
    }
    let skills = infinity_storage::dao::skills::training::current(&f.db,f.actor.character).await.unwrap();
    for (ty,level) in TARGETS { assert!(skills.iter().any(|skill|skill.type_id==ty && skill.level>=level)); }
    let high_before = before.iter().find(|skill|skill.type_id==3300).unwrap();
    assert!(skills.iter().find(|skill|skill.type_id==3300).unwrap()==high_before);
    let queue = infinity_storage::dao::skills::queue::list(&f.db,f.actor.character).await.unwrap();
    assert_eq!(queue.len(),1);
    assert_eq!((queue[0].type_id,queue[0].to_level,queue[0].start_time),(3301,4,None));
    capture.finish();
    f.clear_notifications();
    let duplicate_fit = f.key(806);
    refused(invoke(&mut f.client,"crateService","ClaimFitting",&[Value::Int(source),Value::Int(i64::from(FIT))],None,Some(duplicate_fit)).await);
    // Reopening the remaining unit earns new entitlements; an old transport claim cannot spend them.
    let reopen = f.key(803);
    let second_skill = f.key(804);
    let duplicate_skill = f.key(805);
    invoke(&mut f.client,"crateService","OpenCrate",&[Value::Int(source)],None,Some(reopen)).await.unwrap();
    refused(invoke(&mut f.client,"crateService","ClaimFitting",&[Value::Int(source),Value::Int(i64::from(FIT))],None,Some(fit_claim)).await);
    assert_eq!(load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap().iter().filter(|item|item.type_id==SHIP).count(),1);
    invoke(&mut f.client,"crateService","ClaimSkillBundle",&[Value::Int(source),Value::Int(i64::from(BUNDLE))],None,Some(second_skill)).await.unwrap();
    let repeated = infinity_storage::dao::skills::training::current(&f.db,f.actor.character).await.unwrap();
    assert_eq!(repeated.len(),skills.len());
    assert!(skills.iter().all(|skill|repeated.contains(skill)));
    refused(invoke(&mut f.client,"crateService","ClaimSkillBundle",&[Value::Int(source),Value::Int(i64::from(BUNDLE))],None,Some(duplicate_skill)).await);
    let second_fitting = f.key(807);
    invoke(&mut f.client,"crateService","ClaimFitting",&[Value::Int(source),Value::Int(i64::from(FIT))],None,Some(second_fitting)).await.unwrap();
    assert_eq!(load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap().iter().filter(|item|item.type_id==SHIP).count(),2);
    cleanup(f).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn special_rewards_refuse_unauthorized_and_unknown_metadata() {
    let mut f = Scene::new().await;
    let source = f.gm(CRATE,1).await;
    let foreign = fixture::create(&f.db).await.unwrap();
    let other = transfers::insert(&f.db,CRATE,foreign.character,f.station,FLAG_HANGAR,1).await.unwrap();
    for item in [source,other] {
        refused(rpc(&mut f.client,"crateService","ClaimFitting",&[Value::Int(item),Value::Int(i64::from(FIT))],false).await);
    }
    refused(rpc(&mut f.client,"crateService","OpenCrate",&[Value::Int(other)],false).await);
    let station = f.station;
    f.client.session.apply(vec![("stationid",Value::None)]);
    refused(rpc(&mut f.client,"crateService","OpenCrate",&[Value::Int(source)],false).await);
    refused(rpc(&mut f.client,"crateService","ClaimFitting",&[Value::Int(source),Value::Int(i64::from(FIT))],false).await);
    f.client.session.apply(vec![("stationid",Value::Int(station))]);
    for id in [17,i32::MAX] {
        refused(rpc(&mut f.client,"ship","GetShipFittingInfo",&[Value::Int(i64::from(id))],false).await);
        refused(rpc(&mut f.client,"crateService","ClaimFitting",&[Value::Int(source),Value::Int(i64::from(id))],false).await);
    }
    for ty in [53530,49708] {
        let item = f.gm(ty,1).await;
        refused(rpc(&mut f.client,"crateService","OpenCrate",&[Value::Int(item)],false).await);
        assert_eq!(quantity(&f.db,item).await,1);
    }
    assert_eq!(quantity(&f.db,source).await,1);
    assert_eq!(quantity(&f.db,other).await,1);
    assert!(f.db.query("SELECT source_item_id FROM game.crate_special_rewards WHERE character_id=$1", &[&f.actor.character]).await.unwrap().is_empty());
    fixture::cleanup(&f.db,foreign).await.unwrap();
    cleanup(f).await;
}
