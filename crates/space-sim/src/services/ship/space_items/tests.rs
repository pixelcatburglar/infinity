//! Real dispatch and persisted outcomes for ordinary cargo transfers.
use super::*;
use marshal::Value;
use infinity_storage::dao::items::{loading::ItemQuery, space_items::{self, SpaceItem}};
use crate::tests::catch_scenario;
pub(in crate::services::ship) mod fixture;
use fixture::CargoFixture;
mod secure;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn jettison_batch_manual_cargo_and_create_cooldown() {
    let mut b = CargoFixture::new().await;
    let result = catch_scenario(Box::pin(async {
        let (ship, owner) = (b.f.ship,b.f.owner);
        let a = b.item(b.commodity,2,FLAG_CARGO).await;
        let c = b.item(b.commodity,3,FLAG_CARGO).await;
        let illegal = b.item(TYPE_PLASTIC_WRAP,1,FLAG_CARGO).await;
        assert_eq!(b.ship("Jettison", &[Value::list([])]).await.unwrap(), Value::tuple([Value::list([]),Value::list([])]));
        let answer = b.ship("Jettison", &[Value::list([Value::Int(a),Value::Int(c),Value::Int(illegal)])]).await.unwrap();
        assert_eq!(answer,Value::tuple([Value::list([Value::Int(a),Value::Int(c)]),Value::list([])]));
        let root = b.jetcan().await;
        assert_eq!(b.row(illegal).await.location_id,ship);
        assert_eq!((b.row(a).await.location_id,b.row(c).await.location_id),(root.item_id,root.item_id));
        assert_eq!(b.inv(root.item_id,"List",&[]).await.unwrap().items().unwrap().len(),2);
        assert!(!b.empty(root.item_id).await);
        let add = b.item(b.commodity,1,FLAG_CARGO).await;
        b.inv(root.item_id,"Add",&[Value::Int(add),Value::Int(ship)]).await.unwrap();
        assert_eq!(b.row(add).await.location_id,root.item_id);
        for id in [a,c,add] { b.inv(ship,"Add",&[Value::Int(id),Value::Int(root.item_id)]).await.unwrap(); }
        assert!(b.inv(root.item_id,"List",&[]).await.unwrap().items().unwrap().is_empty());
        b.f.world.with(b.f.system, |_| ()).await.unwrap();
        assert!(b.empty(root.item_id).await);
        assert_eq!(b.root(root.item_id).await.expires_at,root.expires_at);
        let refusal = b.ship("Jettison",&[Value::list([Value::Int(a)])]).await;
        assert!(matches!(refusal,Err(CallError::User{..})));
        assert_eq!((b.row(a).await.location_id,b.row(a).await.quantity,b.row(a).await.owner_id),(ship,2,owner));
        let count: i64 = b.f.db.query_one("SELECT count(*) AS count FROM game.space_item_state s JOIN game.items i USING(item_id) WHERE s.kind=$1 AND i.owner_id=$2",
            &[&KIND_JETCAN,&owner]).await.unwrap().get("count");
        assert_eq!(count,1);
        assert!(b.ship("Scoop",&[Value::Int(root.item_id)]).await.is_err());
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn packaged_box_drop_and_whole_cargo_fleet_scoop() {
    let mut b = CargoFixture::new().await;
    let result = catch_scenario(Box::pin(async {
        let online = b.f.world.online_session(b.f.owner);
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        b.f.client.notify_tx = tx.clone();
        crate::space::session_change::test_support::register_elapsed(&b.f.world, b.f.owner, tx);
        b.f.world.set_online_session(b.f.owner, online);
        let (source,ids) = b.boxes(3,2).await;
        assert_eq!(ids.len(),2);
        assert_ne!(ids[0],ids[1]);
        assert_eq!((b.row(source).await.quantity,b.row(source).await.singleton),(1,false));
        let source_row = b.row(source).await;
        let expected = vec![infinity_service::items::item_row(&source_row),
            infinity_service::items::item_change_dict([(infinity_core::consts::IX_STACK_SIZE, Value::Int(2))]), Value::None];
        assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected),
            "Drop must deliver the split source quantity change, not only the explicit root notice");
        let ship = b.f.ship;
        let child = b.item(b.commodity,2,FLAG_CARGO).await;
        b.inv(ids[0],"Add",&[Value::Int(child),Value::Int(ship)]).await.unwrap();
        b.f.set(ship,dogma::ATTR_FLEET_HANGAR_CAPACITY,0.0).await;
        let state = b.root(ids[0]).await;
        assert!(b.ship("ScoopToFleetHangar",&[Value::Int(ids[0])]).await.is_err());
        assert_eq!(b.row(ids[0]).await.location_id,b.f.system);
        assert_eq!(b.row(child).await.location_id,ids[0]);
        assert_eq!(b.root(ids[0]).await.expires_at,state.expires_at);
        b.f.set(ship,dogma::ATTR_FLEET_HANGAR_CAPACITY,1e9).await;
        for (id,method,flag) in [(ids[0],"Scoop",FLAG_CARGO),(ids[1],"ScoopToFleetHangar",FLAG_FLEET_HANGAR)] {
            let before = b.root(id).await;
            while notices.try_recv().is_ok() {}
            assert_eq!(b.ship(method,&[Value::Int(id)]).await.unwrap(),Value::None);
            let row = b.row(id).await;
            assert_eq!((row.location_id,row.flag_id,row.quantity,row.singleton),(ship,flag,1,true));
            let expected = vec![infinity_service::items::item_row(&row),
                infinity_service::items::item_change_dict([(infinity_core::consts::IX_LOCATION_ID, Value::Int(b.f.system)),
                    (infinity_core::consts::IX_FLAG, Value::Int(0))]), Value::None];
            assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(event, args)| event == "OnItemChange" && args == expected),
                "{method} must deliver its original item movement payload to the acting pilot");
            assert!(b.f.world.ball(b.f.system,id).await.is_none());
            assert!(space_items::get(&b.f.db,id).await.unwrap().is_none());
            assert!(space_items::receipt(&b.f.db,before.deployment_id).await.unwrap().is_some());
        }
        assert_eq!(b.row(child).await.location_id,ids[0]);
        // The same real producer also serves the client's Launch-for-self Jettison entry.
        let boxed = b.ship("Jettison",&[Value::list([Value::Int(source)])]).await.unwrap();
        assert_eq!(boxed,Value::tuple([Value::list([]),Value::list([Value::Int(source)])]));
        assert!(b.row(source).await.singleton);
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn cold_roots_keep_deadlines_and_collected_expired_roots_do_not_return() {
    let mut b = CargoFixture::new().await;
    let result = catch_scenario(Box::pin(async {
        let (_,boxes) = b.boxes(2,2).await;
        let collected = boxes[0];
        b.ship("Scoop",&[Value::Int(collected)]).await.unwrap();
        let cargo = b.item(b.commodity,4,FLAG_CARGO).await;
        b.ship("Jettison",&[Value::list([Value::Int(cargo)])]).await.unwrap();
        let jetcan = b.jetcan().await;
        let physical = b.root(boxes[1]).await;
        let cold = crate::space::World::new(b.f.db.clone(),b.f.sde.clone(),1);
        cold.system(b.f.system).await.unwrap();
        assert!(cold.ball(b.f.system,collected).await.is_none());
        for root in [&jetcan,&physical] {
            let id = root.item_id;
            assert_eq!(cold.with(b.f.system,move |s|s.deployable(id).unwrap().current.expires_at).await,Some(root.expires_at));
            assert_eq!(b.root(id).await.expires_at,root.expires_at);
            cold.remove_ball(b.f.system,id).await;
            b.f.world.remove_ball(b.f.system,id).await;
        }
        let past = infinity_core::time::filetime_now() - 1;
        for root in [&jetcan,&physical] {
            assert_eq!(b.f.db.execute("UPDATE game.space_item_state SET expires_at=$2 WHERE item_id=$1 AND expires_at=$3 AND pending_terminal IS NULL",
                &[&root.item_id,&past,&root.expires_at]).await.unwrap(),1);
        }
        super::super::deployables::jobs::recover_deadlines(&b.f.db).await.unwrap();
        let expiry = crate::space::World::new(b.f.db.clone(),b.f.sde.clone(),1);
        for root in [&jetcan,&physical] {
            let id = super::super::deployables::jobs::expiry_id(root.deployment_id,past);
            let job = infinity_storage::dao::jobs::lock_job(&b.f.db,&id).await.unwrap().unwrap();
            super::super::deployables::jobs::handle_lifecycle(b.f.db.clone(),expiry.clone(),job).await.unwrap();
        }
        expiry.system(b.f.system).await.unwrap();
        for root in [&jetcan,&physical] {
            assert!(space_items::get(&b.f.db,root.item_id).await.unwrap().is_none());
            let receipt = space_items::receipt(&b.f.db,root.deployment_id).await.unwrap().unwrap();
            assert_eq!(receipt.terminal_kind,"Expired");
            assert_eq!(receipt.expected_expires_at,Some(past));
            assert!(expiry.ball(b.f.system,root.item_id).await.is_none());
        }
        assert!(infinity_service::items::load_items(&b.f.db,&b.f.sde,ItemQuery::Id(cargo)).await.unwrap().is_empty());
        b.f.world.flush_positions().await.unwrap();
        let again = crate::space::World::new(b.f.db.clone(),b.f.sde.clone(),1);
        again.system(b.f.system).await.unwrap();
        for id in [collected,jetcan.item_id,physical.item_id] { assert!(again.ball(b.f.system,id).await.is_none()); }
        assert_eq!(b.row(collected).await.location_id,b.f.ship);
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
