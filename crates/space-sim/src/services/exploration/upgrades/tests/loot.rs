//! Shared last-container player flow for a natural upgrade escalation and an
//! explicitly selected, actually allocated blueprint-positive fixture site.
use crate::client::Client;
use crate::services::exploration::{container_hacked, fact_context, state};
use infinity_core::consts::{BLUEPRINT_COPY_QUANTITY, CATEGORY_BLUEPRINT, FLAG_CARGO};
use infinity_service::{call::{Call, CallError}, items::load_items};
use infinity_storage::dao::{industry, items::loading::ItemQuery};
use infinity_service::facts::FactOrigin;
use marshal::Value;

async fn inventory_binding(client: &mut Client, root: i64) -> Result<Value, CallError> {
    let args = [Value::Int(root)];
    let empty = Value::Dict(Vec::new());
    let reply = crate::services::inventory::dispatch(client, &Call { request: None, service: "invbroker", method: "GetInventoryFromId",
        args: &args, kwargs: &empty, bound: false, bind_params: None }).await.unwrap()?;
    let Value::Callback(callback) = reply else { panic!("inventory must return a bound callback") };
    let object_id = marshal::loads(callback.as_bytes().unwrap()).unwrap().items().unwrap()[0].as_text().unwrap().into_owned();
    Ok(client.bound[&object_id].1.clone())
}

pub(super) async fn take_last_container(client: &mut Client, site_id: i64) {
    take(client, site_id, false).await;
}

pub(super) async fn take_last_blueprint(client: &mut Client, site_id: i64) {
    take(client, site_id, true).await;
}

async fn take(client: &mut Client, site_id: i64, require_bpc: bool) {
    let site = state().sites.get(&site_id).unwrap().clone();
    let definition = crate::services::exploration::dungeons::definition(&site).unwrap();
    assert_eq!(definition.special_loot_chance, 0.1, "the real published special probability is unchanged");
    let containers = site.containers.as_ref().expect("real scene materialized its containers");
    assert_eq!(containers.len(), 7, "public exploration escalation layout");
    let last = *containers.last().unwrap();
    let character = client.session.int("charid").unwrap();
    let ship = client.session.int("shipid").unwrap();
    let context = fact_context(client, FactOrigin::Natural);
    for &container in &containers[..containers.len() - 1] {
        container_hacked(&client.db, &client.world, container, character, context.clone()).await.unwrap();
    }
    assert!(!state().sites[&site_id].hacked.contains(&last));
    // The same live, in-range can must remain inaccessible until its hack commits.
    let mut locked_loot: Vec<_> = load_items(&client.db, &client.sde, ItemQuery::Location(last)).await.unwrap()
        .iter().map(|item| (item.item_id, infinity_service::items::item_row(item))).collect();
    locked_loot.sort_by_key(|(id, _)| *id);
    assert!(matches!(inventory_binding(client, last).await,
        Err(CallError::User { dict, .. }) if dict.iter().any(|(key, value)|
            key == "notify" && value == &Value::unicode(infinity_core::messages::CONTAINER_LOCKED_NEEDS_ANALYZER))),
        "the real inventory bind must refuse the unhacked can at the analyzer lock guard");
    let mut unchanged: Vec<_> = load_items(&client.db, &client.sde, ItemQuery::Location(last)).await.unwrap()
        .iter().map(|item| (item.item_id, infinity_service::items::item_row(item))).collect();
    unchanged.sort_by_key(|(id, _)| *id);
    assert_eq!(unchanged, locked_loot, "refused access must not change the generated can contents");
    container_hacked(&client.db, &client.world, last, character, context).await.unwrap();

    let empty = Value::Dict(Vec::new());
    let mut bindings = Vec::new();
    for root in [last, ship] {
        bindings.push(inventory_binding(client, root).await.unwrap());
    }
    crate::services::inventory::dispatch(client, &Call { request: None, service: crate::services::inventory::INVENTORY,
        method: "List", args: &[], kwargs: &empty, bound: true, bind_params: Some(&bindings[0]) }).await.unwrap().unwrap();
    let loot = load_items(&client.db, &client.sde, ItemQuery::Location(last)).await.unwrap();
    let item = if require_bpc {
        loot.iter().find(|item| item.category_id == i64::from(CATEGORY_BLUEPRINT)
            && item.quantity == BLUEPRINT_COPY_QUANTITY && item.singleton)
            .expect("the selected durable data escalation identity generates a real special BPC")
    } else {
        loot.first().expect("the natural escalation must provide real loot for inventory pickup")
    };
    let item_id = item.item_id;
    if require_bpc {
        let before = industry::blueprint(&client.db, item_id).await.unwrap().unwrap();
        assert!(before.copy && before.singleton);
        assert_eq!((before.runs, before.me, before.te), (1, 0, 0));
    }
    let kwargs = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO)))]);
    let args = [Value::list([Value::Int(item_id)]), Value::Int(last)];
    crate::services::inventory::dispatch(client, &Call { request: None, service: crate::services::inventory::INVENTORY,
        method: "MultiAdd", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&bindings[1]) }).await.unwrap().unwrap();
    let moved = load_items(&client.db, &client.sde, ItemQuery::Id(item_id)).await.unwrap().pop().unwrap();
    assert_eq!((moved.owner_id, moved.location_id, moved.flag_id, moved.quantity), (character, ship, FLAG_CARGO, item.quantity));
    assert_eq!((moved.type_id, moved.singleton), (item.type_id, item.singleton));
    if require_bpc {
        assert_eq!(moved.quantity, BLUEPRINT_COPY_QUANTITY);
        let copy = industry::blueprint(&client.db, item_id).await.unwrap().unwrap();
        assert!(copy.copy && copy.singleton);
        assert_eq!((copy.runs, copy.me, copy.te), (1, 0, 0));
    }
}
