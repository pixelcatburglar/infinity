//! The abandon -> detached cold restore -> scoop custody chain.

use crate::services::fighters::tests::fixture::{self, Carrier};

/// One complete custody flow through the real RPCs: a controlled squadron is
/// abandoned (the ball and roster stay, the tube frees, control ends and the
/// old command no longer reaches it), a fresh world restores the detached
/// physical object without a controller, and a legal scoop conserves item,
/// members and slot resources. The still-controlled squadron refuses scoop;
/// a second abandon and the stale recall both refuse.
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn abandon_restores_detached_and_scoop_conserves_the_squadron() {
    use marshal::Value;
    if fixture::run_isolated(concat!(module_path!(), "::abandon_restores_detached_and_scoop_conserves_the_squadron")) { return; }
    let carrier = Carrier::create().await;
    let identity = carrier.identity();
    let settings = infinity_config::scheduler::SchedulerConfig { retry_base_secs: 1, ..Default::default() };
    let world = carrier.world(&settings);
    let cold = carrier.world(&settings);
    let login = crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, _peer, mut client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), world.clone(), std::sync::Arc::new(infinity_config::Config::default()), login).await;
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    client.notify_tx = sender.clone();
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    client.session.apply(vec![
        ("charid", Value::Int(identity.char_id)), ("shipid", Value::Int(identity.ship_id.unwrap())),
        ("solarsystemid", Value::Int(identity.system_id.unwrap())), ("solarsystemid2", Value::Int(identity.system_id.unwrap())), ("stationid", Value::None),
    ]);
    let outcome = crate::tests::catch_scenario(async {
        let flag = 159i64;
        let empty = Value::Dict(vec![]);
        let squadron = fixture::launch_in_space(&carrier, &world, flag).await;
        while notices.try_recv().is_ok() {}

        let scoop_args = [Value::Int(squadron), Value::Int(i64::from(infinity_core::consts::FLAG_FIGHTER_BAY))];
        let controlled_scoop = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdScoopAbandonedFighterFromSpace", args: &scoop_args, kwargs: &empty, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut client, &controlled_scoop).await.unwrap().is_err(), "a still-controlled squadron must refuse scoop");

        let header = infinity_storage::dao::fighters::read(&carrier.db, squadron).await.unwrap().unwrap();
        let roster_generation = header.roster_generation;
        let members_before = infinity_storage::dao::fighters::members::list(&carrier.db, squadron, roster_generation).await.unwrap();
        let states_before = infinity_storage::dao::fighters::abilities::member_states_read(&carrier.db, squadron, roster_generation).await.unwrap();
        let quantity = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(squadron)).await.unwrap().pop().unwrap().quantity;

        let abandon_args = [Value::Int(squadron)];
        let abandon = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdAbandonFighter", args: &abandon_args, kwargs: &empty, bound: false, bind_params: None };
        assert_eq!(crate::lua::dispatch(&mut client, &abandon).await.unwrap().unwrap(), Value::None);

        let record = infinity_storage::dao::fighters::read(&carrier.db, squadron).await.unwrap().unwrap();
        assert!(record.controller_ship_id.is_none() && record.controller_character_id.is_none() && record.state == crate::space::fighters::tubes::INSPACE);
        let tube = infinity_storage::dao::fighters::tubes::list(&carrier.db, carrier.ship).await.unwrap().into_iter().find(|row| row.tube_flag == flag as i32).unwrap();
        assert_eq!(tube.phase.as_str(), crate::space::fighters::tubes::EMPTY);
        assert!(tube.squadron_id.is_none() && tube.task.is_none());
        let item = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(squadron)).await.unwrap().pop().unwrap();
        assert_eq!((item.location_id, item.flag_id, item.quantity, item.owner_id), (carrier.system, 0, quantity, carrier.owner));
        assert!(world.with(carrier.system, move |system| system.ball(squadron).is_some()
            && system.installed_squadron(squadron).is_some()
            && system.control_snapshot(squadron).is_some_and(|control| control.controller.is_none())).await.unwrap());
        assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(name, args)| name == "OnFighterRemovedFromController" && args == vec![Value::Int(squadron), Value::Int(flag)]));

        let refused = super::super::recall(&identity, &carrier.db, &world, &carrier.sde, &[(flag, squadron)]).await.unwrap();
        assert_eq!(refused[0].outcome, super::super::RecallOutcome::Refused);
        let again = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdAbandonFighter", args: &abandon_args, kwargs: &empty, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut client, &again).await.unwrap().is_err(), "a second abandon cannot reclaim the actor");
        cold.system(carrier.system).await.unwrap();
        let restored = cold.with(carrier.system, move |system| Some((
            system.ball(squadron).is_some(),
            system.installed_squadron(squadron).is_some_and(|(squadron, _, _)| squadron.identity().is_some_and(|identity| identity.controller_ship.is_none())),
            system.control_snapshot(squadron).is_some_and(|control| control.controller.is_none() && control.controller_owner.is_none()),
        ))).await.unwrap();
        assert_eq!(restored, Some((true, true, true)), "the detached squadron restores its physical object without a controller");

        let (_cold_listener, _cold_peer, mut cold_client) = crate::services::tests::connected_client(carrier.db.clone(), carrier.sde.clone(), cold.clone(), std::sync::Arc::new(infinity_config::Config::default()),
            crate::handshake::Login { user_id: carrier.account, user_name: "fighter".into(), role: 0, client_id: 1, session_id: 1, language_id: "EN".into() }).await;
        let (cold_sender, mut cold_notices) = tokio::sync::mpsc::unbounded_channel();
        cold_client.notify_tx = cold_sender.clone();
        let _cold_pilot = fixture::bind_launch_pilot(&cold, &carrier, cold_sender).await;
        cold_client.session.apply(vec![
            ("charid", Value::Int(identity.char_id)), ("shipid", Value::Int(identity.ship_id.unwrap())),
            ("solarsystemid", Value::Int(identity.system_id.unwrap())), ("solarsystemid2", Value::Int(identity.system_id.unwrap())), ("stationid", Value::None),
        ]);

        let scoop = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdScoopAbandonedFighterFromSpace", args: &scoop_args, kwargs: &empty, bound: false, bind_params: None };
        assert_eq!(crate::lua::dispatch(&mut cold_client, &scoop).await.unwrap().unwrap(), Value::None);
        fixture::assert_item_notices(&mut cold_notices, &[squadron]);

        let moved = infinity_service::items::load_items(&carrier.db, &carrier.sde, infinity_storage::dao::items::loading::ItemQuery::Id(squadron)).await.unwrap().pop().unwrap();
        assert_eq!((moved.location_id, moved.flag_id, moved.owner_id, moved.quantity, moved.singleton), (carrier.ship, infinity_core::consts::FLAG_FIGHTER_BAY, carrier.owner, quantity, true));
        let record = infinity_storage::dao::fighters::read(&carrier.db, squadron).await.unwrap().unwrap();
        assert_eq!(record.state.as_str(), crate::space::fighters::tubes::EMPTY);
        let members_after = infinity_storage::dao::fighters::members::list(&carrier.db, squadron, roster_generation).await.unwrap();
        assert_eq!(members_after.len(), members_before.len());
        for (after, before) in members_after.iter().zip(&members_before) {
            assert_eq!(
                (after.squadron_id, after.roster_generation, after.ordinal, after.member_incarnation, after.shield),
                (before.squadron_id, before.roster_generation, before.ordinal, before.member_incarnation, before.shield),
            );
        }
        assert_eq!(infinity_storage::dao::fighters::abilities::member_states_read(&carrier.db, squadron, roster_generation).await.unwrap(), states_before);
        assert!(!cold.with(carrier.system, move |system| system.ball(squadron).is_some() || system.installed_squadron(squadron).is_some()).await.unwrap());
        let duplicate = infinity_service::call::Call { request: None, service: "fighterMgr", method: "CmdScoopAbandonedFighterFromSpace", args: &scoop_args, kwargs: &empty, bound: false, bind_params: None };
        assert!(crate::lua::dispatch(&mut cold_client, &duplicate).await.unwrap().is_err(), "a committed scoop cannot run twice");
    }).await;
    world.fighters_close_public();
    world.fighters_drain().await;
    cold.fighters_close_public();
    cold.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
