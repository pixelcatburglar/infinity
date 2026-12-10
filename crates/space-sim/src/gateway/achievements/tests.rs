//! End-to-end achievement requests, durable receipts and real reward delivery.
//! The original catalogue has no category milestones or ISK rewards. A synthetic
//! ACHV fixture passes the same loader/compiler; no production content is changed.
//! Captures contain its metadata, actual responses and delivered notice frames.
mod support;
use std::sync::Arc;
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use serde_json::json;
use infinity_core::consts::{ROLE_QA, UUID_LEN};
use crate::{gateway::{Gateway, message::{named, msg_field, child, set, identifier}}, services::{achievements::{self, RewardSource}, tests::fixture}};
use support::{call, uuid_request, claim_request, notices, online, hex};

const GET: &str = "eve_public.achievement.api.GetRequest";
const CATEGORY: &str = "eve_public.achievement.category.api.GetRequest";
const UNCLAIMED: &str = "eve_public.achievement.reward.api.GetUnclaimedRequest";
const COMPLETE: &str = "eve_public.achievement.api.admin.CompleteRequest";
const RESET: &str = "eve_public.achievement.api.admin.ResetRequest";
fn id(n: u8) -> achievements::Uuid { let mut id = [0; UUID_LEN]; id[UUID_LEN - 1] = n; id }
fn page(size: u32, token: &str) -> DynamicMessage {
    let mut request = named(UNCLAIMED).unwrap();
    let mut page = child(&request.descriptor(), "page").unwrap();
    set(&mut page, "size", PV::U32(size)).unwrap();
    set(&mut page, "token", PV::String(token.into())).unwrap();
    set(&mut request, "page", PV::Message(page)).unwrap();
    request
}
async fn setup() -> (Arc<Gateway>, fixture::Fixture, tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)>) {
    let config = infinity_config::Config::load(crate::progress::mining_record_size()).unwrap();
    crate::tests::init_config_with(config.game_config());
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let mut sde = crate::sde::load(&db).await.unwrap();
    let title = *sde.character_titles.iter().next().unwrap().0;
    let item_type = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(infinity_core::consts::CATEGORY_CHARGE) && ty.market_group_id.is_some() && sde.is_tradable(ty.type_id)).unwrap().type_id;
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let bytes = BYTES.get_or_init(|| infinity_content::testing::achievement_bytes(u32::try_from(item_type).unwrap(), title));
    sde.achievements = infinity_content::testing::achievements(bytes);
    let metadata = sde.achievements.checkpoint_metadata();
    support::capture(json!({"id":"synthetic-catalogue","kind":"catalogue","fixture":true,"bytes":hex(bytes),"version":metadata.version,"crc":metadata.crc,"item_type":item_type,"title":hex(&title)}));
    sde.achievement_policy = crate::lua::content::achievement_progression::compile(&sde.achievements, &sde.types, &sde.map, &sde.character_titles).unwrap();
    let sde = Arc::new(sde);
    let registry = crate::progress::Registry::new(vec![], vec![achievements::progress::registration()]).unwrap();
    let registry = crate::progress::tests::fixture_registry(&db, registry).await;
    let db = db.with_progress_registry(registry);
    let world = crate::space::World::new(db.clone(), sde, 1);
    let gateway = Gateway::new(db, world, Arc::new(config));
    let owner = fixture::create(&gateway.db).await.unwrap();
    gateway.db.execute("UPDATE game.accounts SET role=$2 WHERE user_id=$1", &[&owner.account, &ROLE_QA]).await.unwrap();
    let station = gateway.world.sde().map.stations().next().map(|station| station.station_id);
    gateway.db.execute("UPDATE game.characters SET station_id=$2,home_station_id=$2 WHERE character_id=$1", &[&owner.character,&station]).await.unwrap();
    let receiver = online(&gateway, owner, station);
    (gateway, owner, receiver)
}

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database and CONFIG; run exact in a fresh process"]
async fn achievement_gateway_queries_claims_and_reset() {
    let (gateway, owner, _receiver) = setup().await;
    let reward_station=gateway.world.online_session(owner.character).unwrap().station_id.unwrap();
    let (ship,system)=fixture::travel::achievement_gate_trip(&gateway.db,&gateway.world,gateway.config.clone(),owner,2).await;
    let mut receiver=support::after_trip(&gateway,owner,ship,system);
    let mut stream = crate::gateway::tests::notice_stream(&gateway.world, [31; UUID_LEN], owner.character, 128);
    let result = crate::tests::catch_scenario(async {
        let mut unauthenticated=crate::gateway::tests::envelope(&uuid_request(GET,"achievement",&id(2)),owner.account,owner.character,vec![31;UUID_LEN]);
        unauthenticated.authoritative_context=None;
        let refused=crate::gateway::requests::handle_request(&gateway,unauthenticated,None).await;
        assert_eq!(refused.status_code,401);
        assert_eq!(refused.payload.unwrap().type_url,"type.googleapis.com/eve_public.achievement.api.GetResponse");
        call(&gateway, owner, "category-as-achievement-404", &uuid_request(GET, "achievement", &id(1)), 404, json!({})).await;
        let zero=call(&gateway,owner,"fresh-zero",&uuid_request(GET,"achievement",&id(2)),200,json!({"progress":0,"checklist":null,"completed":false,"milestones":[]})).await;
        assert!(zero.has_field_by_name("not_completed") && zero.has_field_by_name("progress_value"));
        let keys=support::pending(&gateway,owner.character).await;
        assert_eq!(keys.len(),4,"two legal gate trips journal both arrival and gate facts");
        for key in keys {
            support::apply(&gateway,key.clone()).await;
            assert!(matches!(support::apply(&gateway,key).await,crate::progress::ApplyOutcome::AlreadyApplied));
        }
        for (n, label, progress, milestones) in [(2, "get-cumulative", Some(2), vec![hex(&id(5)),hex(&id(15))]), (3,"get-checklist",None,vec![hex(&id(6))]), (4,"get-set",None,vec![hex(&id(7))])] {
            let state = achievements::queries::get_achievement(&gateway.db, gateway.world.sde(), owner.character, id(n)).await.unwrap();
            let checklist = match &state.progress { achievements::Progress::Cumulative(_) => None, achievements::Progress::Checklist(items) => Some(items) };
            let response = call(&gateway, owner, label, &uuid_request(GET, "achievement", &id(n)), 200, json!({"progress":progress,"checklist":checklist,"completed":true,"milestones":milestones})).await;
            assert!(response.has_field_by_name("completed_date"));
            assert_eq!(response.get_field_by_name("reached_milestones").unwrap().as_list().unwrap().len(), state.reached_milestones.len());
            match &state.progress {
                achievements::Progress::Cumulative(value) => assert_eq!(*value,2),
                achievements::Progress::Checklist(items) => assert_eq!(items.values().map(|values|values.len()).sum::<usize>(),2),
            }
        }
        let category = achievements::queries::get_category(&gateway.db, gateway.world.sde(), owner.character, id(1)).await.unwrap();
        assert_eq!(category.score,4,"each earned achievement milestone counts once, not once per ancestor");
        call(&gateway, owner, "category-score", &uuid_request(CATEGORY,"category",&id(1)), 200, json!({"score":category.score,"milestones":category.reached_milestones.iter().map(|m|hex(&m.milestone)).collect::<Vec<_>>()})).await;
        let mut request = named("eve_public.achievement.showcase.api.GetCharacterScoreRequest").unwrap();
        let character = identifier(&request.descriptor(),"character",PV::U32(u32::try_from(owner.character).unwrap())).unwrap();
        set(&mut request,"character",PV::Message(character)).unwrap();
        call(&gateway,owner,"character-score",&request,200,json!({"score":category.score})).await;
        let rows=achievements::queries::get_unclaimed(&gateway.db,owner.character,None,i64::MAX).await.unwrap();
        let achievement_count=rows.iter().filter(|row|matches!(row.source,RewardSource::Achievement{..})).count();
        let category_count=rows.len()-achievement_count;
        call(&gateway,owner,"unclaimed",&page(100,""),200,json!({"achievement_count":achievement_count,"category_count":category_count,"next_page":null})).await;
        let first=call(&gateway,owner,"unclaimed-first",&page(1,""),200,json!({})).await;
        let token=crate::gateway::message::str_field(&msg_field(&first,"next_page").unwrap(),"token");
        assert!(!token.is_empty());
        let other=fixture::create(&gateway.db).await.unwrap();
        call(&gateway,other,"foreign-page-token",&page(1,&token),400,json!({})).await;
        fixture::cleanup(&gateway.db,other).await.unwrap();
        let achievement=RewardSource::Achievement{achievement:id(2),milestone:id(15)};
        let before = support::assets(&gateway,owner.character).await;
        call(&gateway,owner,"claim-achievement",&claim_request(achievement,false),200,json!({})).await;
        call(&gateway,owner,"claim-duplicate",&claim_request(achievement,false),410,json!({})).await;
        call(&gateway,owner,"claim-category",&claim_request(RewardSource::Category{category:id(1),milestone:id(8)},false),200,json!({})).await;
        call(&gateway,owner,"claim-category-ui",&claim_request(RewardSource::Category{category:id(1),milestone:id(13)},true),200,json!({})).await;
        let after = support::assets(&gateway,owner.character).await;
        assert_eq!(after.cents-before.cents,1300);
        assert_eq!(after.points-before.points,23);
        assert_eq!(after.titles.len(),before.titles.len()+1);
        assert!(infinity_storage::dao::character_titles::equipped(&gateway.db,owner.character).await.unwrap().is_none(),"reward never auto-equips");
        let new_items=&after.items[before.items.len()..];
        assert_eq!(new_items.len(),2);
        let mut quantities:Vec<_>=new_items.iter().map(|item|item.1).collect();
        quantities.sort_unstable();
        assert_eq!(quantities,vec![1,i64::MAX]);
        assert_eq!(quantities.iter().map(|q|u128::try_from(*q).unwrap()).sum::<u128>(),u128::from(i64::MAX as u64)+1);
        assert!(new_items.iter().all(|item|item.2==reward_station && item.3==infinity_core::consts::FLAG_HANGAR));
        call(&gateway,owner,"unclaimed-next",&page(1,&token),200,json!({})).await;
        let emitted=notices(&mut stream,owner.character,"earned");
        for name in ["eve_public.achievement.api.ProgressedNotice","eve_public.achievement.api.CompletedNotice","eve_public.achievement.category.api.ProgressedNotice","eve_public.achievement.milestone.api.ReachedNotice","eve_public.achievement.category.milestone.api.ReachedNotice","eve_public.achievement.definition.version.api.CheckVersionNotice"] {
            assert!(emitted.iter().any(|notice|notice.descriptor().full_name()==name),"{name}");
        }
        let mut ordinary=Vec::new();
        while let Ok((name,_))=receiver.try_recv(){ordinary.push(name);}
        assert!(ordinary.iter().any(|name|name=="OnFreeSkillPointsChanged"));
        assert!(ordinary.iter().any(|name|name=="OnItemChange"));
        assert!(ordinary.iter().any(|name|name=="OnAccountChange"));
        assert_eq!(ordinary.iter().filter(|name|name.as_str()=="OnItemChange").count(),2);
        call(&gateway,owner,"reset",&uuid_request(RESET,"achievement",&id(2)),200,json!({})).await;
        call(&gateway,owner,"recomplete",&uuid_request(COMPLETE,"achievement",&id(2)),200,json!({})).await;
        call(&gateway,owner,"claim-after-reset",&claim_request(achievement,false),410,json!({})).await;
        assert_eq!(support::assets(&gateway,owner.character).await,after,"reset/recomplete cannot redeliver paid assets");
        let mut session=gateway.world.online_session(owner.character).unwrap();session.role=0;gateway.world.set_online_session(owner.character,Some(session));
        call(&gateway,owner,"ordinary-admin-refused",&uuid_request(COMPLETE,"achievement",&id(2)),403,json!({})).await;
    }).await;
    gateway.world.remove_ball(system,ship).await;
    gateway.world.unregister_pilot_generation(owner.character,None);
    fixture::cleanup(&gateway.db,owner).await.unwrap();
    if let Err(panic)=result{std::panic::resume_unwind(panic);}
}

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database and CONFIG; run exact in a fresh process"]
async fn achievement_reset_cutoff_keeps_delayed_facts_out() {
    let (gateway,owner,_receiver)=setup().await;
    let (ship,system)=fixture::travel::achievement_gate_trip(&gateway.db,&gateway.world,gateway.config.clone(),owner,1).await;
    let _receiver=support::after_trip(&gateway,owner,ship,system);
    let result=crate::tests::catch_scenario(async {
        let pending=support::pending(&gateway,owner.character).await;
        assert_eq!(pending.len(),2);
        call(&gateway,owner,"cutoff-reset",&uuid_request(RESET,"achievement",&id(2)),200,json!({})).await;
        for key in pending {
            support::apply(&gateway,key.clone()).await;
            assert!(matches!(support::apply(&gateway,key).await,crate::progress::ApplyOutcome::AlreadyApplied));
        }
        let state=achievements::queries::get_achievement(&gateway.db,gateway.world.sde(),owner.character,id(2)).await.unwrap();
        assert!(matches!(state.progress,achievements::Progress::Cumulative(0)));
        assert!(state.completed_at.is_none() && state.reached_milestones.is_empty());
        assert!(achievements::queries::get_unclaimed(&gateway.db,owner.character,None,100).await.unwrap().is_empty());
        call(&gateway,owner,"qa-only-complete",&uuid_request(COMPLETE,"achievement",&id(2)),200,json!({})).await;
        let state=achievements::queries::get_achievement(&gateway.db,gateway.world.sde(),owner.character,id(2)).await.unwrap();
        assert!(state.completed_at.is_some());
        call(&gateway,owner,"cutoff-reset-all",&named("eve_public.achievement.api.admin.ResetAllRequest").unwrap(),200,json!({})).await;
        assert_eq!(achievements::queries::get_character_score(&gateway.db,owner.character).await.unwrap(),0);
    }).await;
    gateway.world.remove_ball(system,ship).await;
    gateway.world.unregister_pilot_generation(owner.character,None);
    fixture::cleanup(&gateway.db,owner).await.unwrap();
    if let Err(panic)=result{std::panic::resume_unwind(panic);}
}

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database and CONFIG; run exact in a fresh process"]
async fn achievement_reward_refusal_is_atomic_and_qa_is_persisted() {
    let (gateway,owner,mut receiver)=setup().await;
    let result=crate::tests::catch_scenario(async {
        let station=gateway.world.online_session(owner.character).unwrap().station_id;
        // A real character in space without a home station has no item destination.
        gateway.db.execute("UPDATE game.characters SET station_id=NULL,home_station_id=NULL WHERE character_id=$1",&[&owner.character]).await.unwrap();
        let source=RewardSource::Achievement{achievement:id(2),milestone:id(15)};
        call(&gateway,owner,"refusal-complete",&uuid_request(COMPLETE,"achievement",&id(2)),200,json!({})).await;
        while receiver.try_recv().is_ok() {}
        let before=support::assets(&gateway,owner.character).await;
        call(&gateway,owner,"no-delivery-station",&claim_request(source,false),409,json!({})).await;
        assert_eq!(support::assets(&gateway,owner.character).await,before);
        assert!(receiver.try_recv().is_err(),"refused bundle publishes no partial wallet/SP/item notification");
        gateway.db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1",&[&owner.character,&station]).await.unwrap();
        call(&gateway,owner,"valid-delivery-station",&claim_request(source,false),200,json!({})).await;
        let mut add=uuid_request("eve_public.achievement.api.admin.AddProgressRequest","achievement",&id(19));
        set(&mut add,"progress_delta",PV::U64(u64::MAX)).unwrap();
        call(&gateway,owner,"exact-u64-add",&add,200,json!({})).await;
        let exact=call(&gateway,owner,"exact-u64-get",&uuid_request(GET,"achievement",&id(19)),200,json!({})).await;
        assert_eq!(exact.get_field_by_name("progress_value").unwrap().as_u64(),Some(u64::MAX));
        call(&gateway,owner,"exact-u64-reset",&uuid_request(RESET,"achievement",&id(19)),200,json!({})).await;
        call(&gateway,owner,"missing-admin-progress",&uuid_request("eve_public.achievement.api.admin.AddProgressRequest","achievement",&id(2)),400,json!({})).await;
        gateway.db.execute("UPDATE game.accounts SET role=0 WHERE user_id=$1",&[&owner.account]).await.unwrap();
        call(&gateway,owner,"persisted-qa-refused",&uuid_request(COMPLETE,"achievement",&id(4)),403,json!({})).await;
        let untouched=achievements::queries::get_achievement(&gateway.db,gateway.world.sde(),owner.character,id(4)).await.unwrap();
        assert!(untouched.completed_at.is_none());
    }).await;
    gateway.world.unregister_pilot_generation(owner.character,None);
    fixture::cleanup(&gateway.db,owner).await.unwrap();
    if let Err(panic)=result{std::panic::resume_unwind(panic);}
}
