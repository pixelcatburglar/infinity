//! Original consumer field contracts for skyhook snapshots and notices.
use super::*;
use infinity_storage::dao::skyhooks::{SkyhookRow, StockRow};
use crate::{lua::content::sov_infrastructure::Definitions, services::skyhooks::model::Projection};
fn projection() -> Projection {
    let facts = Definitions { resources: infinity_sde::sov_resources::Resources {
        planets: vec![infinity_sde::sov_resources::Planet { planet: 7, power: 10, workforce: 42, reagents: vec![infinity_sde::sov_resources::Reagent { type_id: 9, cycle_period: 60, amount_per_cycle: 5, secured_percentage: 50, secured_capacity: 100, unsecured_capacity: 100 }] }], stars: vec![]
    }, major: 1, minor: 0, patch: 0, digest: "a".repeat(64) };
    let version = facts.package_version();
    Projection {
        row: SkyhookRow { item_id: 100, silo_id: Some(101), system_id: 3, planet_id: 7, corporation_id: 8, alliance_id: None, take_acl: None, active: true, state: "online".into(), revision: 1, content_version: "1".into(), definitions_version: version.clone(), settled_at: infinity_core::consts::FILETIME_UNIX_EPOCH, deployed_at: infinity_core::consts::FILETIME_UNIX_EPOCH, activation_at: None, reinforced_until: None, repair_at: None, window_start: Some(infinity_core::consts::FILETIME_UNIX_EPOCH), window_end: Some(infinity_core::time::filetime_deadline_from_seconds_saturating(infinity_core::consts::FILETIME_UNIX_EPOCH, 60)), window_generation: 1, window_announced: true, window_open: true, link_character: None, link_ship: None, link_started: None, link_complete: None, link_alerts: 0, shield: 1.0, armor: 1.0, hull: 1.0, silo_shield: 1.0, x: 0.0, y: 0.0, z: 0.0 },
        stocks: vec![StockRow { item_id: 100, type_id: 9, secure: 2, surplus: 3, phase: 0, split_phase: 50, credit_num: 0, credit_den: 1, secure_credit_num: 0, secure_credit_den: 1 }], definitions: Arc::new(facts),
    }
}
#[test]
fn get_and_subscribed_notices_preserve_current_version_and_distinct_workforce_fields() {
    use prost::Message;
    let projection = projection();
    for request in [GET, LOCAL, CORPORATION] {
        let mut result = message::response_for(request).unwrap();
        if request == GET { wire::fill(&mut result, &projection, "workforce").unwrap(); }
        else {
            let mut row = child(&result.descriptor(), "skyhooks").unwrap();
            wire::fill(&mut row, &projection, "workforce").unwrap();
            set(&mut result, "skyhooks", Value::List(vec![Value::Message(row)])).unwrap();
        }
        let decoded = DynamicMessage::decode(result.descriptor(), result.encode_to_vec().as_slice()).unwrap();
        let row = if request == GET { decoded } else { decoded.get_field_by_name("skyhooks").unwrap().as_list().unwrap()[0].as_message().unwrap().clone() };
        assert_eq!(message::msg_field(&row, "workforce").unwrap().get_field_by_name("amount").unwrap().as_u64(), Some(42));
        let version = message::msg_field(&row, "planet_resources_definitions_version").unwrap();
        let current = wire::version(&projection.definitions).unwrap();
        for field in ["major", "minor", "patch", "build_tags", "prerelease_tags"] {
            assert_eq!(version.get_field_by_name(field), current.get_field_by_name(field));
        }
    }
    let local = wire::all_local_notice(3, std::slice::from_ref(&projection)).unwrap();
    let entries = local.get_field_by_name("skyhooks").unwrap();
    let row = entries.as_list().unwrap()[0].as_message().unwrap();
    assert!(row.has_field_by_name("effective_workforce"));
    let definitions = wire::definitions_notice(&projection.row, &projection.definitions).unwrap();
    assert!(definitions.has_field_by_name("planet_resources_definitions_version"));
    wire::simulation_notice(&projection.row, &projection.stocks).unwrap();
    wire::activation_notice(&projection.row).unwrap();
    wire::workforce_notice(&projection.row, &projection.definitions).unwrap();
    for kind in ["Scheduled", "Started", "Ended"] { wire::window_notice(&projection.row, kind).unwrap(); }
}
#[test]
fn malformed_admin_cycle_is_not_admitted_as_now() {
    let mut request = message::named(MODIFY).unwrap();
    sequential(&mut request, "skyhook", 100).unwrap();
    let mut reagent = child(&request.descriptor(), "reagents").unwrap();
    sequential(&mut reagent, "reagent", 9).unwrap();
    set(&mut reagent, "now", Value::Bool(false)).unwrap();
    set(&mut request, "reagents", Value::List(vec![Value::Message(reagent)])).unwrap();
    let identity = Identity { char_id: 1, ship_id: None, corp_id: 8, station_id: None, system_id: Some(3) };
    assert!(decode(MODIFY, &request, identity).is_err());
}

mod probe;

/// Called by the real deployment flow with a separately registered ordinary pilot.
#[cfg(feature = "tests-content")]
pub(crate) async fn ordinary_admin_refusals(gateway: &crate::gateway::Gateway, user: i64, character: i64, item: i64, silo: i64) {
    use infinity_storage::dao::skyhooks as rows;
    let before = rows::read(&gateway.db, item).await.unwrap().unwrap();
    let stocks = rows::stocks(&gateway.db, item).await.unwrap();
    let now = infinity_core::time::filetime_now();
    let mut modify = message::named(MODIFY).unwrap();
    sequential(&mut modify, "skyhook", u64::try_from(item).unwrap()).unwrap();
    let mut reagent = child(&modify.descriptor(), "reagents").unwrap();
    sequential(&mut reagent, "reagent_type", u64::try_from(stocks[0].type_id).unwrap()).unwrap();
    set(&mut reagent, "secured_stock", Value::U32(1)).unwrap();
    set(&mut reagent, "unsecured_stock", Value::U32(1)).unwrap();
    set(&mut reagent, "now", Value::Bool(true)).unwrap();
    set(&mut modify, "reagents", Value::List(vec![Value::Message(reagent)])).unwrap();
    let mut schedule = message::named(SCHEDULE).unwrap();
    sequential(&mut schedule, "skyhook", u64::try_from(item).unwrap()).unwrap();
    timestamp(&mut schedule, "vulnerability_start", now).unwrap();
    timestamp(&mut schedule, "vulnerability_end", infinity_core::time::filetime_deadline_from_seconds_saturating(now, 60)).unwrap();
    for request in [modify, schedule] {
        let response = crate::gateway::sov_resources::tests::send(gateway, &request, user, character).await;
        assert_eq!(response.status_code, 403);
        assert!(response.payload.is_none());
    }
    let context = HandlerContext::for_request(gateway, crate::gateway::Caller { user_id: Some(user), character_id: Some(character) }).await.unwrap();
    let identity = context.require_online().unwrap();
    let resources = Resources { db: gateway.db.clone(), sde: gateway.world.sde().clone(), world: gateway.world.clone() };
    let error = skyhooks::theft::initiate(resources, identity, silo, true).await.unwrap_err();
    match error {
        CallError::User { dict, .. } => assert!(dict.iter().any(|(key, value)| key == "notify" && value.as_text().as_deref() == Some(infinity_core::messages::INSUFFICIENT_ROLE_FOR_OPERATION))),
        error => panic!("ordinary Quick must fail GM authority, got {error:?}"),
    }
    assert_eq!(rows::stocks(&gateway.db, item).await.unwrap(), stocks);
    assert_eq!(format!("{:?}", rows::read(&gateway.db, item).await.unwrap().unwrap()), format!("{before:?}"));
}

/// Shared real gateway reads, used by online publication and isolated recovery.
#[cfg(feature = "tests-content")]
pub(crate) async fn player_reads(gateway: &crate::gateway::Gateway, user: i64, character: i64, item: i64, corporation: i64, system: i64) {
    use infinity_wire::protocol::Response;
    let current = lua::current_sov_resources().unwrap();
    let expected_version = wire::version(&current).unwrap();
    let decode_response = |response: Response, request: &str| {
        assert_eq!(response.status_code, 200);
        let payload = response.payload.unwrap();
        DynamicMessage::decode(message::response_for(request).unwrap().descriptor(), payload.value.as_slice()).unwrap()
    };
    for name in [GET, LOCAL, CORPORATION] {
        let mut request = message::named(name).unwrap();
        if name == GET { sequential(&mut request, "skyhook", u64::try_from(item).unwrap()).unwrap(); }
        if name == CORPORATION { sequential(&mut request, "corporation", u64::try_from(corporation).unwrap()).unwrap(); }
        let response = crate::gateway::sov_resources::tests::send(gateway, &request, user, character).await;
        let decoded = decode_response(response, name);
        if name == LOCAL {
            let solar_system = message::msg_field(&decoded, "solar_system").unwrap();
            assert_eq!(solar_system.descriptor().get_field_by_name("sequential").unwrap().kind(), prost_reflect::Kind::Uint64);
            assert_eq!(solar_system.get_field_by_name("sequential").unwrap().as_u64(), Some(u64::try_from(system).unwrap()));
        }
        let row = if name == GET { decoded } else {
            let entries = decoded.get_field_by_name("skyhooks").unwrap();
            entries.as_list().unwrap().iter().filter_map(|entry| entry.as_message()).find(|entry| message::msg_field(entry, "skyhook").unwrap().get_field_by_name("sequential").unwrap().as_u64() == Some(u64::try_from(item).unwrap())).unwrap().clone()
        };
        let version = message::msg_field(&row, "planet_resources_definitions_version").unwrap();
        for field in ["major", "minor", "patch", "build_tags", "prerelease_tags"] {
            assert_eq!(version.get_field_by_name(field), expected_version.get_field_by_name(field));
        }
        assert!(row.has_field_by_name("workforce"));
    }
    let stored = infinity_storage::dao::skyhooks::read(&gateway.db, item).await.unwrap().unwrap();
    assert_eq!(stored.definitions_version, current.package_version());
    lua::retained_skyhooks(&stored.content_version).unwrap();

    let mut all = message::named(crate::gateway::sov_resources::PLANETS).unwrap();
    set(&mut all, "no_known_version", Value::Bool(true)).unwrap();
    let response = crate::gateway::sov_resources::tests::send(gateway, &all, user, character).await;
    let definitions = decode_response(response, crate::gateway::sov_resources::PLANETS);
    let public_version = message::msg_field(&definitions, "version").unwrap();
    let mut known = message::named(crate::gateway::sov_resources::PLANETS).unwrap();
    message::nested(&mut known, "known_version", public_version.clone()).unwrap();
    let response = crate::gateway::sov_resources::tests::send(gateway, &known, user, character).await;
    assert_eq!(response.status_code, 304);
    assert!(response.payload.is_none());
    let mut historical = message::named(crate::gateway::sov_resources::VERSION).unwrap();
    message::nested(&mut historical, "version", public_version.clone()).unwrap();
    let response = crate::gateway::sov_resources::tests::send(gateway, &historical, user, character).await;
    decode_response(response, crate::gateway::sov_resources::VERSION);
    let mut unknown_version = public_version;
    let unknown_digest = if current.digest == "0".repeat(64) { "1".repeat(64) } else { "0".repeat(64) };
    set(&mut unknown_version, "build_tags", Value::List(vec![Value::String(unknown_digest)])).unwrap();
    message::nested(&mut historical, "version", unknown_version).unwrap();
    let response = crate::gateway::sov_resources::tests::send(gateway, &historical, user, character).await;
    assert_eq!(response.status_code, 404);
    assert!(response.payload.is_none());
    let stars = message::named(crate::gateway::sov_resources::STARS).unwrap();
    let response = crate::gateway::sov_resources::tests::send(gateway, &stars, user, character).await;
    decode_response(response, crate::gateway::sov_resources::STARS);
}

/// Disabled recovery additionally proves that no executable host or mutation admission exists.
#[cfg(feature = "tests-content")]
pub(crate) async fn disabled_player_reads(gateway: &crate::gateway::Gateway, user: i64, character: i64, item: i64, corporation: i64, system: i64) {
    assert!(!lua::enabled());
    assert!(lua::content_policy(crate::lua::content::skyhooks::NAMESPACE).is_err());
    player_reads(gateway, user, character, item, corporation, system).await;
    let before = infinity_storage::dao::skyhooks::stocks(&gateway.db, item).await.unwrap();
    let mut mutation = message::named(ACTIVATE).unwrap();
    sequential(&mut mutation, "skyhook", u64::try_from(item).unwrap()).unwrap();
    let response = crate::gateway::sov_resources::tests::send(gateway, &mutation, user, character).await;
    assert_ne!(response.status_code, 200, "disabled executable content must not admit a new mutation");
    assert!(response.payload.is_none());
    assert_eq!(infinity_storage::dao::skyhooks::stocks(&gateway.db, item).await.unwrap(), before);
}
