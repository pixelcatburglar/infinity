//! Real secure Drop, anchor, public deadline reads and recovered-root refusal.
//! The native oracle is frozen from the committed anchor phase and authored
//! lifetime before captured reads. Both manual phases retain real RPC assertions.
use super::*;
use crate::services::drones::tests::fixture::Fixture;
use infinity_core::consts::{dogma, FLAG_CARGO, GROUP_SECURE_CARGO_CONTAINER, GROUP_SOLAR_SYSTEM};
use infinity_service::call::{Call, CallError};
use infinity_storage::dao::items::space_items;
use serde_json::json;
#[path = "../../../tests/expiry_language_capture.rs"]
mod expiry_language_capture;
use expiry_language_capture::Capture;

async fn expiry(c: &mut Client, capture: &mut Option<Capture>, id: &str, item: i64, binding: i64) -> CallResult {
    if let Some(capture) = capture {
        capture.dispatch(c, id, "beyonce", "GetContainerExpiryDate", vec![Value::Int(item)], vec![], true, Some(Value::Int(binding))).await
    } else {
        crate::services::dispatch(c, &Call { request: None, service: "beyonce", method: "GetContainerExpiryDate",
            args: &[Value::Int(item)], kwargs: &Value::None, bound: true, bind_params: Some(&Value::Int(binding)) }).await
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE and published content; run this exact test in its own process"]
async fn secure_expiry_public() {
    let mut f = Fixture::real_system().await;
    let result = crate::tests::catch_scenario(Box::pin(async {
        f.relocate_legal().await;
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        crate::services::tests::fixture::start_content_host(&config, &f.db, &f.sde, &f.world).await;
        f.client.session.apply(vec![("userid", Value::Int(f.account))]);
        f.world.set_online_session(f.owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
        let type_id = f.sde.types.iter().filter(|ty| ty.published == Some(true)
            && ty.group_id == Some(GROUP_SECURE_CARGO_CONTAINER)
            && ty.volume.is_some_and(|v| v.is_finite() && v > 0.0)
            && crate::services::inventory::secure::anchor_delay(&f.sde, ty.type_id).is_ok_and(|delay| delay > 0))
            .min_by(|a, b| a.volume.unwrap().total_cmp(&b.volume.unwrap())).unwrap().type_id;
        crate::services::ship::anchor_fixture::grant_required_skills(&f, type_id).await;
        let item: i64 = f.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,$2,$3,$4,1,false) RETURNING item_id",
            &[&type_id, &f.owner, &f.ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        let system = f.system;
        let park = Value::tuple([Value::Int(system), Value::Int(GROUP_SOLAR_SYSTEM)]);
        let drop = crate::services::dispatch(&mut f.client, &Call { request: None, service: "ship", method: "Drop",
            args: &[Value::list([Value::tuple([Value::Int(item), Value::Int(1)])]), Value::None, Value::Bool(false)],
            kwargs: &Value::None, bound: true, bind_params: Some(&park) }).await.unwrap();
        assert_eq!(drop, Value::Dict(vec![(Value::Int(item), Value::list([Value::Int(item)]))]));
        let policy = crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE).unwrap();
        let lifetime = policy.fields_deployables().unwrap().ordinary().unwrap().secure.unwrap().lifetime_seconds;
        let ticks = infinity_core::time::filetime_ticks_from_seconds(lifetime);
        let mut uncaptured = None;
        let mut capture = None;
        let mut anchoring_expected = None;
        assert!(matches!(expiry(&mut f.client, &mut uncaptured, "free", item, system).await, Err(CallError::User { .. })));
        for (effect, phase, next) in [(dogma::EFFECT_ANCHOR_DROP, "anchoring", "anchored"), (dogma::EFFECT_ANCHOR_LIFT, "unanchoring", "active")] {
            crate::services::dispatch(&mut f.client, &Call { request: None, service: "dogmaIM", method: "Activate",
                args: &[Value::Int(item), Value::Int(i64::from(effect))], kwargs: &Value::None, bound: true, bind_params: Some(&park) }).await.unwrap();
            let pending = space_items::get(&f.db, item).await.unwrap().unwrap();
            assert_eq!(pending.phase, phase);
            let expected = pending.phase_started_at + ticks;
            assert_eq!(pending.expires_at, expected);
            if phase == "anchoring" { anchoring_expected = Some(expected); }
            else { assert!(expected >= anchoring_expected.unwrap()); }
            assert!(f.world.after(system, 1000).await);
            assert!(!f.world.ball(system, item).await.unwrap().free, "native caller waits for the non-free projection");
            assert_eq!(expiry(&mut f.client, &mut uncaptured, phase, item, system).await.unwrap(), Value::Int(expected));
            assert!(f.world.after(system, (pending.anchor_delay_ms + 100).try_into().unwrap()).await);
            let job = infinity_storage::dao::jobs::lock_job(&f.db,
                &crate::services::ship::deployables::jobs::lifecycle_id(pending.deployment_id, pending.revision)).await.unwrap().unwrap();
            crate::services::ship::deployables::jobs::handle_lifecycle(f.db.clone(), f.world.clone(), job).await.unwrap();
            assert!(f.world.after(system, 1000).await);
            if next == "anchored" {
                let anchored = space_items::get(&f.db, item).await.unwrap().unwrap();
                assert_eq!(anchored.expires_at, expected);
                assert_eq!(anchored.phase_started_at + ticks, expected);
                let refusal = json!({"kind":"UserError", "message":infinity_core::messages::MSG_CUSTOM_NOTIFY});
                let expectations = ["anchored", "other_system", "recovered"].into_iter().map(|id| {
                    let success = id == "anchored";
                    json!({"id":id,"expected":if success {json!(expected)} else {json!(null)},
                        "error":if success {json!(null)} else {refusal.clone()},
                        "deployment":{"phase_started_at":anchored.phase_started_at,"lifetime_ticks":ticks,"expires_at":expected}})
                }).collect();
                capture = Capture::new("secure_expiry_public", expectations);
                let (reader, reader_ship) = f.add_pilot().await;
                f.world.register_pilot(reader, f.client.notify_tx.clone());
                f.client.session.apply(vec![("charid",Value::Int(reader)),("shipid",Value::Int(reader_ship))]);
                f.world.set_online_session(reader, infinity_core::session::OnlineSession::from_session(&f.client.session));
                assert_ne!(reader, f.owner);
                assert_eq!(expiry(&mut f.client, &mut capture, "anchored", item, system).await.unwrap(), Value::Int(expected));
                if let Some(capture) = &mut capture { capture.facts("anchored", json!({"owner":f.owner,"reader":reader,
                    "deployment":{"phase_started_at":anchored.phase_started_at,"lifetime_ticks":ticks,"expires_at":anchored.expires_at}})); }
                let other = f.sde.map.systems().find(|row| row.solar_system_id != system).unwrap().solar_system_id;
                assert!(matches!(expiry(&mut f.client, &mut capture, "other_system", item, other).await, Err(CallError::User { .. })));
                f.client.session.apply(vec![("charid",Value::Int(f.owner)),("shipid",Value::Int(f.ship))]);
            }
        }
        crate::services::dispatch(&mut f.client, &Call { request: None, service: "ship", method: "Scoop",
            args: &[Value::Int(item)], kwargs: &Value::None, bound: true, bind_params: Some(&park) }).await.unwrap();
        assert!(matches!(expiry(&mut f.client, &mut capture, "recovered", item, system).await, Err(CallError::User { .. })));
        assert!(space_items::get(&f.db, item).await.unwrap().is_none());
        if let Some(capture) = capture { capture.finish(); }
    })).await;
    let cleanup = crate::tests::catch_scenario(Box::pin(
        crate::services::ship::space_items::tests::fixture::cleanup(f))).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    if let Err(panic) = cleanup { std::panic::resume_unwind(panic); }
}
