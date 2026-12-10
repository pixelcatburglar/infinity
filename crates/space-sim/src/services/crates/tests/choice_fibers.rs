//! Recipient-bound filament rewards remain bound through real inventory operations.
//! Uses native choices and existing split/merge/market/contract consumers; no binding rewrite.
use super::{*, choice_fixture::*, choice_catalogue::open_checked, choice_sources::CHOICES, choice_capture::{Capture,expected}};
use infinity_core::consts::GROUP_STATION;
use serde_json::json;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real startup SDE"]
async fn bound_choice_fibers_preserve_assets_and_refuse_transfer() {
    let _catalogue=std::sync::LazyLock::force(&CHOICES);
    let mut f=Scene::new().await;
    let result=crate::tests::catch_scenario(async {
        let mut expected_bound=Vec::new();
        if let Some(paid)=f.paid().await {
            let paid_type=load_items(&f.db,ItemQuery::Id(paid)).await.unwrap()[0].type_id;
            let (ty,count,binding)=CHOICES.iter().find(|(id,_)| *id==paid_type).unwrap().1[0];
            let paid_reward=open_checked(&mut f,"fibers-paid",paid,paid_type,1,ty,count,binding,100).await;
            if binding { expected_bound.push(paid_reward); }
        } else { f.seasonal().await; }
        let source=f.gm(78996,6).await;
        let options=&CHOICES.iter().find(|(id,_)| *id==78996).unwrap().1;
        let mut rewards=Vec::new();
        for (index,&(ty,count,binding)) in options.iter().enumerate() {
            let id=open_checked(&mut f,&format!("fiber-{ty}"),source,78996,6-i64::try_from(index).unwrap(),ty,count,binding,200+i64::try_from(index).unwrap()).await;
            rewards.push(id);
        }
        let first=rewards[0];
        let second=open_checked(&mut f,"fiber-second",source,78996,1,47904,1,true,300).await;
        let hangar=f.hangar();
        let merge=Value::list([Value::tuple([Value::Int(second),Value::Int(first),Value::Int(1)])]);
        assert_eq!(invoke(&mut f.client,"invInventory","MultiMerge",&[merge,Value::Int(f.station)],Some(&hangar),None).await.unwrap(),Value::None);
        assert_eq!(quantity(&f.db,first).await,2); assert_eq!(quantity(&f.db,second).await,0);
        let station_params=Value::tuple([Value::Int(f.station),Value::Int(GROUP_STATION)]);
        let before=load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap().iter().map(|i| i.item_id).collect::<std::collections::BTreeSet<_>>();
        let split_reply=invoke(&mut f.client,"invbroker","SplitStack",&[Value::Int(f.station),Value::Int(first),Value::Int(1),Value::Int(f.actor.character)],Some(&station_params),None).await.unwrap();
        let allocated=load_items(&f.db,ItemQuery::Owner(f.actor.character)).await.unwrap().into_iter().filter(|i| !before.contains(&i.item_id)).collect::<Vec<_>>();
        assert_eq!(allocated.len(),1);
        let split=allocated[0].item_id;
        f.ids.push(split);
        assert_eq!(split_reply.as_int(),Some(split));
        assert_eq!((quantity(&f.db,first).await,quantity(&f.db,split).await),(1,1));
        assert_eq!(bound(&f.db,split).await,Some(f.actor.character));
        let ordinary=f.gm(47904,3).await;
        f.client.outbox.clear();
        refused(invoke(&mut f.client,"invInventory","MultiMerge",&[Value::list([Value::tuple([Value::Int(split),Value::Int(ordinary),Value::Int(1)])]),Value::Int(f.station)],Some(&hangar),None).await);
        assert_eq!(quantity(&f.db,ordinary).await,3); assert_eq!(quantity(&f.db,split).await,1); assert!(f.client.outbox.is_empty());
        let sale=infinity_service::values::keyval([("stationID",Value::Int(f.station)),("typeID",Value::Int(47904)),("itemID",Value::Int(split)),("price",Value::Float(1.0)),("quantity",Value::Int(1)),("officeID",Value::None)]);
        refused(invoke(&mut f.client,"marketProxy","PlaceMultiSellOrder",&[Value::list([sale]),Value::Bool(false),Value::Int(1),Value::None],None,None).await);
        let contract=Value::dict([("contractType",Value::Int(i64::from(infinity_economy::contracts::TYPE_ITEM_EXCHANGE))),("startStationID",Value::Int(f.station)),("itemList",Value::list([Value::tuple([Value::Int(split),Value::Int(1)])]))]);
        refused(invoke(&mut f.client,"contractProxy","CreateContract",&[contract],None,None).await);
        assert_eq!(bound(&f.db,split).await,Some(f.actor.character));
        assert_eq!((quantity(&f.db,first).await,quantity(&f.db,split).await,quantity(&f.db,ordinary).await),(1,1,3));
        // Binding of an ordinary-choice source is inherited independently of native loot flags.
        let bound_source=f.gm(72409,1).await;
        invoke(&mut f.client,"invInventory","QABound",&[Value::Int(bound_source)],Some(&hangar),None).await.unwrap();
        let chip=open_checked(&mut f,"bound-source-chip",bound_source,72409,1,64095,20,true,400).await;
        expected_bound.extend(rewards);
        expected_bound.extend([split,chip]);
        expected_bound.sort_unstable();
        let (mut reconnect,peer)=crate::services::tests::client(f.db.clone(),f.actor.character).await;
        reconnect.session.apply(vec![("stationid",Value::Int(f.station)),("shipid",Value::Int(f.ship))]);
        f.client=reconnect; drop(peer);
        let bindings=infinity_storage::dao::items::soul_bound::bindings(&f.db,&expected_bound).await.unwrap();
        assert_eq!(bindings.len(),expected_bound.len());
        assert!(bindings.values().all(|&owner| owner==f.actor.character));
        let expected_values=expected_bound.iter().map(|&id| json!({"itemID":id,"bound":1,"ownerID":f.actor.character})).collect::<Vec<_>>();
        let mut capture=Capture::freeze("fiber-reconnect",vec![expected("fiber-reconnect.request","request","invbroker","ListSoulBound",json!([[],{}])),expected("fiber-reconnect.response","response","invbroker","ListSoulBound",json!(expected_values))]);
        capture.record("fiber-reconnect.request","request","invbroker","ListSoulBound",&Value::tuple([Value::tuple([]),Value::Dict(vec![])]));
        let value=invoke(&mut f.client,"invInventory","ListSoulBound",&[],Some(&hangar),None).await.unwrap();
        capture.record("fiber-reconnect.response","response","invbroker","ListSoulBound",&value);
        assert_eq!(value,Value::list(expected_bound.iter().map(|&id| infinity_service::soul_bound::binding_value(id,f.actor.character,true))));
        capture.finish();
        assert!(f.db.query("SELECT order_id FROM game.market_orders WHERE char_id=$1",&[&f.actor.character]).await.unwrap().is_empty());
        assert!(f.db.query("SELECT contract_id FROM game.contracts WHERE issuer_id=$1",&[&f.actor.character]).await.unwrap().is_empty());
    }).await;
    f.clean().await;
    completed(result);
}
