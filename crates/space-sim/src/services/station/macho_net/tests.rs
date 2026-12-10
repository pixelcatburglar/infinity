//! Daily-goal flags returned by the connected machoNet service adapter.
//! Mirrors dailygoals/client/featureFlag.py and machoNet.GetGlobalConfig.
//! Uses the existing connected-client and static-data fixtures; no player rows
//! or gameplay operations are needed to request global configuration.

use super::*;
use std::sync::Arc;

#[path = "../../../handshake/tests/capture.rs"]
mod capture;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn global_config_advertises_daily_goal_switches() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    for enabled in [true, false] {
        let mut cfg = infinity_config::Config::default();
        cfg.game.daily_goals.enabled = enabled;
        cfg.game.daily_goals.payments_enabled = enabled;
        let login = crate::handshake::Login {
            user_id: 1, user_name: "configuration-capture".into(), role: 0,
            client_id: 1, session_id: 1, language_id: "EN".into(),
        };
        let (_listener, _peer, mut client) = crate::services::tests::connected_client(
            db.clone(), sde.clone(), world.clone(), Arc::new(cfg), login,
        ).await;
        let kwargs = Value::dict([] as [(&str, Value); 0]);
        let call = Call { request: None,
            service: "machoNet", method: "GetGlobalConfig", args: &[],
            kwargs: &kwargs, bound: false, bind_params: None,
        };
        let response = dispatch(&mut client, &call).await.expect("machoNet owns GetGlobalConfig").unwrap();
        capture::assert_flags(&response, enabled);
        capture::record("services::station::macho_net::tests::global_config_advertises_daily_goal_switches",
            if enabled { "rpc-enabled" } else { "rpc-disabled" }, &response);
    }
}
