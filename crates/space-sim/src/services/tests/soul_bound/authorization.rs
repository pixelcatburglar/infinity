//! GM authorization, private inventory wire, atomic paid unbinding and preferences.
use super::*;
use super::capture::{Capture, expected};
use serde_json::json;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; target under two minutes"]
async fn gm_private_wire_atomic_unbinding_and_preferences() {
    let mut f = Station::new().await;
    let owner = f.actor.character;
    let outsider = fixture::create(&f.db).await.unwrap();
    let kind = f.client.sde.types.iter().find(|t| t.published == Some(true) && f.client.sde.is_tradable(t.type_id) && t.category_id == Some(infinity_core::consts::CATEGORY_CHARGE) && f.client.sde.soul_bound.rule(t.type_id).is_some()).unwrap().type_id;
    let rule = f.client.sde.soul_bound.rule(kind).unwrap();
    let (material_type, fee) = (rule.type_id, rule.amount);
    assert!(fee > 0);
    let target = f.stack(kind, 3).await;
    let second = f.stack(kind, 2).await;
    let gm_only = f.stack(kind, 1).await;
    let offer = f.stack(material_type, fee * 5 + 17).await;
    let plain = Value::Dict(vec![]);
    let hangar = f.hangar();
    let list_kwargs = Value::dict([("flag", Value::None)]);
    let unbind_kwargs = Value::dict([("bound_items", Value::list([Value::Int(target), Value::Int(second)])), ("offer_items", Value::list([Value::tuple([Value::Int(offer), Value::Int(fee * 5 + 17)])]))]);
    // Every expected value is fixed before the first gameplay operation. Only
    // fixture IDs and the independently loaded static fee enter this document.
    let mut expectations = Vec::new();
    for (id, service, method, request, response) in [
        ("list.empty", "invbroker", "ListSoulBound", json!([[],{"flag":null}]), json!([])),
        ("gm.bind", "invbroker", "QABound", json!([[target],{}]), json!(null)),
        ("list.bound", "invbroker", "ListSoulBound", json!([[],{"flag":null}]), json!([{"itemID":target,"bound":1,"ownerID":owner}])),
        ("gm.unbind", "invbroker", "QAUnBound", json!([[target],{}]), json!(null)),
        ("paid.unbind", "soulBound", "UnbindItems", json!([[],{"bound_items":[target,second],"offer_items":[[offer,fee*5+17]]}]), json!(null)),
        ("filter.false", "soulBound", "GetIndustryJobSoulBoundFilterState", json!([[],{}]), json!(false)),
        ("filter.set", "soulBound", "SetIndustryJobSoulBoundFilterState", json!([[true],{}]), json!(null)),
        ("filter.true", "soulBound", "GetIndustryJobSoulBoundFilterState", json!([[],{}]), json!(true)),
    ] {
        expectations.push(expected(&format!("{id}.request"), "request", service, method, request));
        expectations.push(expected(&format!("{id}.response"), "response", service, method, response));
    }
    for (id, bound) in [("notice.bound",1),("notice.unbound",0)] {
        expectations.push(expected(id,"notification","soulBound","OnSoulBoundChanged",json!([{"itemID":target,"bound":bound,"ownerID":owner}])));
    }
    let mut capture = Capture::freeze(expectations);
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    let (other_tx, mut private) = tokio::sync::mpsc::unbounded_channel();
    f.client.world.register_pilot(owner, tx);
    f.client.world.register_pilot(outsider.character, other_tx);
    let config=rpc(&mut f.client,"machoNet","GetGlobalConfig",&[],&plain,None).await.unwrap();
    assert_eq!(config.get("soul_bound_system_unbind_enabled"),Some(&Value::str("1")));
    assert_eq!(capture.call("list.empty", &mut f.client,"invInventory","ListSoulBound",&[],&list_kwargs,Some(&hangar)).await.unwrap(),Value::list([]));
    f.client.login.role = 0;
    refused(rpc(&mut f.client,"invInventory","QABound",&[Value::Int(target)],&plain,Some(&hangar)).await);
    assert_eq!(binding(&f.db,target).await,None);
    assert!(notices.try_recv().is_err());
    f.client.login.role = ROLE_GML;
    refused(rpc(&mut f.client,"invInventory","QABound",&[Value::Bool(true)],&plain,Some(&hangar)).await);
    f.client.session.apply(vec![("charid",Value::None)]);
    refused(rpc(&mut f.client,"invInventory","QABound",&[Value::Int(target)],&plain,Some(&hangar)).await);
    f.client.session.apply(vec![("charid",Value::Int(owner))]);
    assert_eq!(capture.call("gm.bind", &mut f.client,"invInventory","QABound",&[Value::Int(target)],&plain,Some(&hangar)).await.unwrap(),Value::None);
    let (event,args) = notices.try_recv().expect("postcommit binding notification");
    assert_eq!(event,"OnSoulBoundChanged");
    assert_eq!(args,vec![bound_value(target,owner,1)]);
    capture.record("notice.bound","notification","soulBound",&event,&Value::Tuple(args));
    assert!(private.try_recv().is_err());
    assert_eq!(capture.call("list.bound",&mut f.client,"invInventory","ListSoulBound",&[],&list_kwargs,Some(&hangar)).await.unwrap(),Value::list([bound_value(target,owner,1)]));
    let foreign = Value::tuple([Value::Int(f.station),Value::Int(crate::services::inventory::CONTAINER_HANGAR),Value::Int(outsider.character)]);
    refused(rpc(&mut f.client,"invInventory","ListSoulBound",&[],&list_kwargs,Some(&foreign)).await);
    assert_eq!(capture.call("gm.unbind", &mut f.client,"invInventory","QAUnBound",&[Value::Int(target)],&plain,Some(&hangar)).await.unwrap(),Value::None);
    let (event,args) = notices.try_recv().unwrap();
    assert_eq!(args,vec![bound_value(target,owner,0)]);
    capture.record("notice.unbound","notification","soulBound",&event,&Value::Tuple(args));
    bind(&mut f.client,target).await;
    bind(&mut f.client,second).await;
    while notices.try_recv().is_ok() {}
    // A mixed batch containing an ordinary item must not debit the valid target.
    let invalid = Value::dict([("bound_items",Value::list([Value::Int(target),Value::Int(gm_only)])),("offer_items",Value::list([Value::tuple([Value::Int(offer),Value::Int(fee*5+17)])]))]);
    refused(rpc(&mut f.client,"soulBound","UnbindItems",&[],&invalid,None).await);
    assert_eq!(quantity(&f.db,offer).await,fee*5+17);
    assert_eq!(binding(&f.db,target).await,Some(owner));
    assert!(notices.try_recv().is_err());
    let insufficient = Value::dict([("bound_items",Value::list([Value::Int(target),Value::Int(second)])),("offer_items",Value::list([Value::tuple([Value::Int(offer),Value::Int(fee*5-1)])]))]);
    refused(rpc(&mut f.client,"soulBound","UnbindItems",&[],&insufficient,None).await);
    assert_eq!(quantity(&f.db,offer).await,fee*5+17);
    assert_eq!(binding(&f.db,second).await,Some(owner));
    assert!(notices.try_recv().is_err());
    assert_eq!(capture.call("paid.unbind",&mut f.client,"soulBound","UnbindItems",&[],&unbind_kwargs,None).await.unwrap(),Value::None);
    assert_eq!(quantity(&f.db,offer).await,17);
    assert_eq!((quantity(&f.db,target).await,quantity(&f.db,second).await),(3,2));
    assert_eq!((binding(&f.db,target).await,binding(&f.db,second).await),(None,None));
    let mut unbound = Vec::new();
    while let Ok((event,args)) = notices.try_recv() { if event == "OnSoulBoundChanged" { unbound.push(args); } }
    unbound.sort_by_key(|args| infinity_economy::contracts::field(&args[0],"itemID").and_then(Value::as_int));
    assert_eq!(unbound,vec![vec![bound_value(target,owner,0)],vec![bound_value(second,owner,0)]]);
    assert!(private.try_recv().is_err());
    refused(rpc(&mut f.client,"soulBound","UnbindItems",&[],&unbind_kwargs,None).await);
    assert_eq!(quantity(&f.db,offer).await,17);
    assert!(notices.try_recv().is_err());
    assert_eq!(capture.call("filter.false",&mut f.client,"soulBound","GetIndustryJobSoulBoundFilterState",&[],&plain,None).await.unwrap(),Value::Bool(false));
    refused(rpc(&mut f.client,"soulBound","SetIndustryJobSoulBoundFilterState",&[Value::Int(1)],&plain,None).await);
    assert_eq!(capture.call("filter.set",&mut f.client,"soulBound","SetIndustryJobSoulBoundFilterState",&[Value::Bool(true)],&plain,None).await.unwrap(),Value::None);
    assert_eq!(capture.call("filter.true",&mut f.client,"soulBound","GetIndustryJobSoulBoundFilterState",&[],&plain,None).await.unwrap(),Value::Bool(true));
    let (mut reconnected,_peer) = crate::services::tests::client(f.db.clone(),owner).await;
    assert_eq!(rpc(&mut reconnected,"soulBound","GetIndustryJobSoulBoundFilterState",&[],&plain,None).await.unwrap(),Value::Bool(true));
    let (mut other,_peer2) = crate::services::tests::client(f.db.clone(),outsider.character).await;
    assert_eq!(rpc(&mut other,"soulBound","GetIndustryJobSoulBoundFilterState",&[],&plain,None).await.unwrap(),Value::Bool(false));
    assert!(notices.try_recv().is_err() && private.try_recv().is_err());
    capture.finish();
    f.client.world.unobserve(outsider.character);
    fixture::cleanup(&f.db,outsider).await.unwrap();
    f.cleanup().await;
}
