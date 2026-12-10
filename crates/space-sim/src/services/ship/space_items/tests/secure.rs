//! Protected-container player flows through real inventory, dogma and ship RPCs.
use super::*;
use infinity_service::call::{Call, CallResult};
use crate::services::inventory::secure::{GENERAL, CONFIGURATION};
use infinity_core::messages;

async fn protected_fixture() -> CargoFixture {
    let mut fixture = CargoFixture::new().await;
    fixture.f.relocate_legal().await;
    let online = infinity_core::session::OnlineSession::from_session(&fixture.f.client.session).unwrap();
    fixture.f.world.set_online_session(fixture.f.owner, Some(online));
    fixture.box_type = fixture.f.sde.types.iter().find(|ty|
        ty.published == Some(true) && ty.group_id == Some(GROUP_SECURE_CARGO_CONTAINER)
            && crate::services::inventory::secure::anchor_delay(&fixture.f.sde, ty.type_id).is_ok()
            && ty.capacity.is_some_and(|capacity| capacity > 0.0)).unwrap().type_id;
    fixture
}
fn reconnect(fixture: &mut CargoFixture) {
    let previous = fixture.f.world.online_session(fixture.f.owner).expect("registered fixture session");
    assert_eq!(previous.session_id, fixture.f.client.session.sid);
    // Session replacement requires a new registration; updating an existing
    // registration intentionally refuses a different connection generation.
    assert!(fixture.f.world.unregister_pilot_generation(fixture.f.owner, Some(previous.session_id)));
    fixture.f.client.session.sid += 1;
    fixture.f.world.register_pilot(fixture.f.owner, fixture.f.client.notify_tx.clone());
    let online = infinity_core::session::OnlineSession::from_session(&fixture.f.client.session).unwrap();
    fixture.f.world.set_online_session(fixture.f.owner, Some(online.clone()));
    assert_eq!(fixture.f.world.online_session(fixture.f.owner), Some(online));
}
#[track_caller]
fn error(result: CallResult, expected: &str) {
    assert!(matches!(result, Err(CallError::User { ref msg, .. }) if msg == expected),
        "expected secure-container refusal {expected}, actual result: {result:?}");
}
async fn anchor(fixture: &mut CargoFixture, item: i64, effect: i32) -> CallResult {
    let params = Value::tuple([Value::Int(fixture.f.system), Value::Int(GROUP_SOLAR_SYSTEM)]);
    crate::services::dispatch(&mut fixture.f.client, &Call { request: None, service: "dogmaIM", method: "Activate",
        args: &[Value::Int(item), Value::Int(i64::from(effect))], kwargs: &Value::None,
        bound: true, bind_params: Some(&params) }).await
}
async fn finish_phase(fixture: &CargoFixture, root: i64) {
    let row = fixture.root(root).await;
    assert!(fixture.f.world.after(fixture.f.system, (row.anchor_delay_ms + 100).try_into().unwrap()).await);
    let job = infinity_storage::dao::jobs::lock_job(&fixture.f.db,
        &super::super::super::deployables::jobs::lifecycle_id(row.deployment_id, row.revision)).await.unwrap().unwrap();
    super::super::super::deployables::jobs::handle_lifecycle(fixture.f.db.clone(), fixture.f.world.clone(), job).await.unwrap();
    assert!(fixture.f.world.after(fixture.f.system, 1000).await);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn protected_nested_inventory_password_rotation_and_retry() {
    let mut b = protected_fixture().await;
    let result = catch_scenario(Box::pin(async {
        let secure_type = b.box_type;
        b.box_type = b.f.sde.types.iter().find(|ty| physical_type(&b.f.sde, ty.type_id)
            && ty.group_id == Some(GROUP_CARGO_CONTAINER) && ty.published == Some(true)
            && ty.capacity.is_some_and(|capacity| capacity > 0.0)).unwrap().type_id;
        let (_, ordinary) = b.boxes(1, 1).await;
        let nested = ordinary[0];
        b.ship("Scoop", &[Value::Int(nested)]).await.unwrap();
        b.box_type = secure_type;
        let (_, protected) = b.boxes(1, 1).await;
        let root = protected[0];
        let ship = b.f.ship;
        b.inv(root, "Add", &[Value::Int(nested), Value::Int(ship)]).await.unwrap();
        let child = b.item(b.commodity, 2, FLAG_CARGO).await;
        b.inv(nested, "Add", &[Value::Int(child), Value::Int(ship)]).await.unwrap();
        assert_eq!(b.inv(root, "HasExistingPasswordSet", &[Value::Int(GENERAL)]).await.unwrap(), Value::Bool(false));
        b.inv(root, "SetPassword", &[Value::Int(GENERAL), Value::None, Value::str("first-pass")]).await.unwrap();
        assert_eq!(b.inv(nested, "List", &[]).await.unwrap().items().unwrap().len(), 1);
        b.inv(root, "SetPassword", &[Value::Int(CONFIGURATION), Value::None, Value::str("config-pass")]).await.unwrap();
        // A new credential revision invalidates an already open nested window.
        error(b.inv(nested, "List", &[]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        error(b.inv(nested, "EnterPassword", &[Value::Int(GENERAL), Value::str("wrong-pass")]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        error(b.inv(ship, "Add", &[Value::Int(child), Value::Int(nested)]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        assert_eq!((b.row(child).await.location_id, b.row(child).await.quantity), (nested, 2));
        b.inv(nested, "EnterPassword", &[Value::Int(GENERAL), Value::str("first-pass")]).await.unwrap();
        assert_eq!(b.inv(nested, "List", &[]).await.unwrap().items().unwrap().len(), 1);
        reconnect(&mut b);
        error(b.inv(nested, "GetCapacity", &[]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        error(b.inv(root, "SetPassword", &[Value::Int(GENERAL), Value::str("first-pass"), Value::str("second-pass")]).await, messages::MSG_SC_CONFIG_PASSWORD_REQUIRED);
        b.inv(root, "EnterPassword", &[Value::Int(CONFIGURATION), Value::str("config-pass")]).await.unwrap();
        b.inv(root, "SetPassword", &[Value::Int(GENERAL), Value::str("first-pass"), Value::str("second-pass")]).await.unwrap();
        reconnect(&mut b);
        error(b.inv(nested, "EnterPassword", &[Value::Int(GENERAL), Value::str("first-pass")]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        b.inv(nested, "EnterPassword", &[Value::Int(GENERAL), Value::str("second-pass")]).await.unwrap();
        b.inv(ship, "Add", &[Value::Int(child), Value::Int(nested)]).await.unwrap();
        assert_eq!((b.row(child).await.location_id, b.row(child).await.quantity, b.row(child).await.owner_id), (ship, 2, b.f.owner));
        assert_eq!(b.row(nested).await.location_id, root);
        let records = infinity_storage::dao::items::secure_containers::get(&b.f.db, root).await.unwrap().unwrap();
        assert_ne!(records.general.unwrap().as_slice(), b"second-pass");
        assert!(records.configuration.is_some());
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn protected_drop_anchor_cold_restore_lift_and_whole_scoop() {
    let mut b = protected_fixture().await;
    let result = catch_scenario(Box::pin(async {
        crate::services::ship::anchor_fixture::grant_required_skills(&b.f, b.box_type).await;
        let root = b.item(b.box_type, 1, FLAG_CARGO).await;
        let ship = b.f.ship;
        let params = Value::tuple([Value::Int(b.f.system), Value::Int(GROUP_SOLAR_SYSTEM)]);
        crate::services::dispatch(&mut b.f.client, &Call { request: None, service: "invbroker", method: "AssembleCargoContainer",
            args: &[Value::Int(root), Value::None, Value::Float(0.0)], kwargs: &Value::None,
            bound: true, bind_params: Some(&params) }).await.unwrap();
        assert_eq!((b.row(root).await.item_id, b.row(root).await.quantity, b.row(root).await.singleton), (root, 1, true));
        assert_eq!(b.inv(root, "HasExistingPasswordSet", &[Value::Int(GENERAL)]).await.unwrap(), Value::Bool(false));
        b.inv(root, "SetPassword", &[Value::Int(GENERAL), Value::None, Value::str("cargo-pass")]).await.unwrap();
        let answer = b.ship("Drop", &[Value::list([Value::tuple([Value::Int(root), Value::Int(1)])]), Value::None, Value::Bool(false)]).await.unwrap();
        let Value::Dict(rows) = answer else { panic!("native per-source Drop result") };
        assert_eq!(rows[0].1, Value::list([Value::Int(root)]));
        let child = b.item(b.commodity, 3, FLAG_CARGO).await;
        b.inv(root, "Add", &[Value::Int(child), Value::Int(ship)]).await.unwrap();
        assert_eq!(anchor(&mut b, root, dogma::EFFECT_ANCHOR_DROP).await.unwrap(), Value::None);
        let pending = b.root(root).await;
        assert_eq!(pending.phase, "anchoring");
        assert_eq!(pending.phase_ready_at - pending.phase_started_at,
            infinity_core::time::filetime_ticks_from_ms(pending.anchor_delay_ms as f64));
        assert!(b.ship("Scoop", &[Value::Int(root)]).await.is_err());
        let cold = crate::space::World::new(b.f.db.clone(), b.f.sde.clone(), 1);
        cold.system(b.f.system).await.unwrap();
        assert_eq!(cold.with(b.f.system, move |system| system.deployable(root).unwrap().current.phase_ready_at).await, Some(pending.phase_ready_at));
        assert!(!cold.ball(b.f.system, root).await.unwrap().free);
        cold.remove_ball(b.f.system, root).await;
        finish_phase(&b, root).await;
        assert_eq!(b.f.world.with(b.f.system, move |system| system.deployable(root).unwrap().current.phase).await, Some("anchored"));
        assert!(b.ship("Scoop", &[Value::Int(root)]).await.is_err());
        b.f.world.flush_positions().await.unwrap();
        let stable = crate::space::World::new(b.f.db.clone(), b.f.sde.clone(), 1);
        stable.system(b.f.system).await.unwrap();
        assert_eq!(stable.with(b.f.system, move |system| system.deployable(root).unwrap().current.phase).await, Some("anchored"));
        assert!(!stable.ball(b.f.system, root).await.unwrap().free);
        stable.remove_ball(b.f.system, root).await;
        anchor(&mut b, root, dogma::EFFECT_ANCHOR_LIFT).await.unwrap();
        assert_eq!(b.root(root).await.phase, "unanchoring");
        assert!(b.ship("Scoop", &[Value::Int(root)]).await.is_err());
        finish_phase(&b, root).await;
        reconnect(&mut b);
        error(b.ship("Scoop", &[Value::Int(root)]).await, messages::MSG_SHP_SCOOP_SECURE_CC);
        error(b.ship("Scoop", &[Value::Int(root), Value::str("wrong-pass")]).await, messages::MSG_SHP_SCOOP_SECURE_CC);
        b.ship("Scoop", &[Value::Int(root), Value::str("cargo-pass")]).await.unwrap();
        assert_eq!((b.row(root).await.location_id, b.row(root).await.owner_id), (ship, b.f.owner));
        assert_eq!((b.row(child).await.location_id, b.row(child).await.quantity), (root, 3));
        assert!(space_items::get(&b.f.db, root).await.unwrap().is_none());
        assert!(b.f.world.ball(b.f.system, root).await.is_none());
        let reloaded = crate::space::World::new(b.f.db.clone(), b.f.sde.clone(), 1);
        reloaded.system(b.f.system).await.unwrap();
        assert!(reloaded.ball(b.f.system, root).await.is_none());
        assert!(infinity_storage::dao::items::secure_containers::get(&b.f.db, root).await.unwrap().unwrap().general.is_some());
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn legacy_secure_container_without_protection_refuses_password_and_transfer() {
    let mut b = protected_fixture().await;
    let result = catch_scenario(Box::pin(async {
        // An assembled legacy asset is a valid fixture, not a deleted or
        // corrupted protection row. Its protection history is unknown.
        let root: i64 = b.f.db.query_one(
            "INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,$2,$3,$4,1,true) RETURNING item_id",
            &[&b.box_type, &b.f.owner, &b.f.ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        error(b.inv(root, "List", &[]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        error(b.inv(root, "HasExistingPasswordSet", &[Value::Int(GENERAL)]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        error(b.inv(root, "EnterPassword", &[Value::Int(GENERAL), Value::str("arbitrary-pass")]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        error(b.inv(root, "SetPassword", &[Value::Int(GENERAL), Value::None, Value::str("arbitrary-pass")]).await, messages::MSG_SC_GENERAL_PASSWORD_REQUIRED);
        let answer = b.ship("Drop", &[Value::list([Value::tuple([Value::Int(root), Value::Int(1)])]), Value::None, Value::Bool(false)]).await.unwrap();
        let Value::Dict(rows) = answer else { panic!("native per-source Drop result") };
        assert!(rows[0].1.items().unwrap()[0].as_int().is_none());
        assert_eq!((b.row(root).await.location_id, b.row(root).await.owner_id, b.row(root).await.quantity), (b.f.ship, b.f.owner, 1));
        assert!(space_items::get(&b.f.db, root).await.unwrap().is_none());
        assert!(infinity_storage::dao::items::secure_containers::get(&b.f.db, root).await.unwrap().is_none());
    })).await;
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn corporate_secure_deployment_anchor_and_custody_preserving_recovery() {
    use infinity_core::consts::containers::{ROLE_EQUIPMENT_CONFIG, FLAG_LOCKED, LOCK_ADDED, PASSWORD_OPEN};
    let mut b = protected_fixture().await;
    let db = b.f.db.clone();
    let original_corp = b.f.client.session.int("corpid").unwrap();
    let corp: i64 = db.query_one("INSERT INTO game.corporations(name,ticker,ceo_id,creator_id,station_id,created) VALUES ('secure-space-'||nextval('game.corporations_corporation_id_seq')::text,'SC'||currval('game.corporations_corporation_id_seq')::text,$1,$1,$2,$3) RETURNING corporation_id",
        &[&b.f.owner, &b.f.sde.map.stations().next().unwrap().station_id, &infinity_core::time::filetime_now()]).await.unwrap().get("corporation_id");
    db.execute("UPDATE game.characters SET corporation_id=$1,corp_roles=0 WHERE character_id=$2", &[&corp, &b.f.owner]).await.unwrap();
    b.f.client.session.apply(vec![("corpid", Value::Int(corp))]);
    reconnect(&mut b);
    let result = catch_scenario(Box::pin(async {
        for group in [GROUP_SECURE_CARGO_CONTAINER, GROUP_AUDIT_LOG_SECURE_CONTAINER] {
            b.box_type = b.f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.group_id == Some(group)
                && crate::services::inventory::secure::anchor_delay(&b.f.sde, ty.type_id).is_ok()
                && ty.capacity.is_some_and(|capacity| capacity > 0.0)).unwrap().type_id;
            crate::services::ship::anchor_fixture::grant_required_skills(&b.f, b.box_type).await;
            let root = b.item(b.box_type, 1, FLAG_CARGO).await;
            let drop_args = [Value::list([Value::tuple([Value::Int(root), Value::Int(1)])]), Value::Int(corp), Value::Bool(false)];
            db.execute("UPDATE game.characters SET corp_roles=0 WHERE character_id=$1", &[&b.f.owner]).await.unwrap();
            let denied = b.ship("Drop", &drop_args).await.unwrap();
            let Value::Dict(rows) = denied else { panic!("native per-source Drop result") };
            assert_eq!(rows[0].1.items().unwrap()[0].items().unwrap()[0].as_text().unwrap(), messages::MSG_PERMISSION_DENIED_NEED_EQUIP_ROLE);
            assert_eq!((b.row(root).await.location_id, b.row(root).await.owner_id), (b.f.ship, b.f.owner));
            db.execute("UPDATE game.characters SET corp_roles=$1 WHERE character_id=$2", &[&ROLE_EQUIPMENT_CONFIG, &b.f.owner]).await.unwrap();
            let Value::Dict(rows) = b.ship("Drop", &drop_args).await.unwrap() else { panic!("native per-source Drop result") };
            assert_eq!(rows[0].1, Value::list([Value::Int(root)]));
            assert_eq!((b.row(root).await.location_id, b.row(root).await.owner_id), (b.f.system, corp));
            b.inv(root, "SetPassword", &[Value::Int(CONFIGURATION), Value::None, Value::str("config-pass")]).await.unwrap();
            b.inv(root, "SetPassword", &[Value::Int(GENERAL), Value::None, Value::str("cargo-pass")]).await.unwrap();
            b.inv(root, "EnterPassword", &[Value::Int(CONFIGURATION), Value::str("config-pass")]).await.unwrap();
            if group == GROUP_AUDIT_LOG_SECURE_CONTAINER {
                b.inv(root, "ALSCConfigSet", &[Value::Int(i64::from(LOCK_ADDED | PASSWORD_OPEN))]).await.unwrap();
            }
            b.inv(root, "EnterPassword", &[Value::Int(GENERAL), Value::str("cargo-pass")]).await.unwrap();
            let child = b.item(b.commodity, 3, FLAG_CARGO).await;
            let ship = b.f.ship;
            b.inv(root, "Add", &[Value::Int(child), Value::Int(ship)]).await.unwrap();
            let child_before = b.row(child).await;
            if group == GROUP_AUDIT_LOG_SECURE_CONTAINER { assert_eq!(child_before.flag_id, FLAG_LOCKED); }
            db.execute("UPDATE game.characters SET corp_roles=0 WHERE character_id=$1", &[&b.f.owner]).await.unwrap();
            error(anchor(&mut b, root, dogma::EFFECT_ANCHOR_DROP).await, messages::MSG_PERMISSION_DENIED_NEED_EQUIP_ROLE);
            assert_eq!(b.root(root).await.phase, "unanchored");
            error(b.ship("Scoop", &[Value::Int(root)]).await, messages::MSG_PERMISSION_DENIED_NEED_EQUIP_ROLE);
            db.execute("UPDATE game.characters SET corp_roles=$1 WHERE character_id=$2", &[&ROLE_EQUIPMENT_CONFIG, &b.f.owner]).await.unwrap();
            reconnect(&mut b);
            error(anchor(&mut b, root, dogma::EFFECT_ANCHOR_DROP).await, messages::MSG_SC_CONFIG_PASSWORD_REQUIRED);
            b.inv(root, "EnterPassword", &[Value::Int(GENERAL), Value::str("cargo-pass")]).await.unwrap();
            b.inv(root, "EnterPassword", &[Value::Int(CONFIGURATION), Value::str("config-pass")]).await.unwrap();
            anchor(&mut b, root, dogma::EFFECT_ANCHOR_DROP).await.unwrap();
            finish_phase(&b, root).await;
            assert!(b.ship("Scoop", &[Value::Int(root)]).await.is_err());
            let cold = crate::space::World::new(b.f.db.clone(), b.f.sde.clone(), 1);
            cold.system(b.f.system).await.unwrap();
            assert_eq!(cold.with(b.f.system, move |system| system.deployable(root).unwrap().current.phase).await, Some("anchored"));
            assert_eq!(cold.ball(b.f.system, root).await.unwrap().owner_id, corp);
            cold.remove_ball(b.f.system, root).await;
            reconnect(&mut b);
            error(anchor(&mut b, root, dogma::EFFECT_ANCHOR_LIFT).await, messages::MSG_SC_CONFIG_PASSWORD_REQUIRED);
            b.inv(root, "EnterPassword", &[Value::Int(GENERAL), Value::str("cargo-pass")]).await.unwrap();
            b.inv(root, "EnterPassword", &[Value::Int(CONFIGURATION), Value::str("config-pass")]).await.unwrap();
            anchor(&mut b, root, dogma::EFFECT_ANCHOR_LIFT).await.unwrap();
            finish_phase(&b, root).await;
            reconnect(&mut b);
            error(b.ship("Scoop", &[Value::Int(root)]).await, messages::MSG_SHP_SCOOP_SECURE_CC);
            b.ship("Scoop", &[Value::Int(root), Value::str("cargo-pass")]).await.unwrap();
            assert_eq!((b.row(root).await.location_id, b.row(root).await.owner_id), (ship, corp));
            let child_after = b.row(child).await;
            assert_eq!((child_after.location_id, child_after.owner_id, child_after.flag_id, child_after.quantity),
                (root, child_before.owner_id, child_before.flag_id, child_before.quantity));
            assert!(space_items::get(&db, root).await.unwrap().is_none());
            assert!(b.f.world.ball(b.f.system, root).await.is_none());
        }
    })).await;
    // This flow owns its corporation; the shared fixture owns only characters.
    let roots: Vec<i64> = db.query("SELECT item_id FROM game.items WHERE owner_id=$1", &[&corp]).await.unwrap().iter().map(|r| r.get("item_id")).collect();
    let deployments: Vec<i64> = db.query("SELECT deployment_id FROM game.space_item_state WHERE item_id=ANY($1) UNION SELECT deployment_id FROM game.deployable_terminal_receipts WHERE source_owner_id=$2", &[&roots, &corp]).await.unwrap().iter().map(|r| r.get("deployment_id")).collect();
    for root in &roots { b.f.world.remove_ball(b.f.system, *root).await; }
    db.execute("DELETE FROM game.jobs WHERE kind=ANY($1) AND ((payload::jsonb->>'deployment_id')::bigint=ANY($2) OR (payload::jsonb->'fact'->>'deployment_id')::bigint=ANY($2))", &[&vec!["deployable-lifecycle", "deployable-terminal"], &deployments]).await.unwrap();
    db.execute("DELETE FROM game.deployable_terminal_receipts WHERE deployment_id=ANY($1)", &[&deployments]).await.unwrap();
    db.execute("DELETE FROM game.space_item_state WHERE deployment_id=ANY($1)", &[&deployments]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE owner_id=$1", &[&corp]).await.unwrap();
    db.execute("UPDATE game.characters SET corporation_id=$1,corp_roles=0 WHERE character_id=$2", &[&original_corp, &b.f.owner]).await.unwrap();
    db.execute("DELETE FROM game.corporations WHERE corporation_id=$1", &[&corp]).await.unwrap();
    b.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
