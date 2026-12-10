//! Daily-goal flags received over the real GPS compatibility exchange.
//! Mirrors carbon/common/script/net/GPS.py and dailygoals/client/featureFlag.py.
//! Uses the dedicated test database's online count; no account is created.
//! Authentication is intentionally not completed: config_vals precedes login.

use super::*;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};

struct Permit;
impl AdmissionPermit for Permit {
    fn blocked(&self, _: &ServerConfig) -> bool { false }
    fn record_failure(&self, _: &ServerConfig) { panic!("configuration capture must not authenticate"); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL"]
async fn login_config_advertises_daily_goal_switches() {
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    for enabled in [true, false] {
        let mut cfg = Config::default();
        cfg.game.daily_goals.enabled = enabled;
        cfg.game.daily_goals.payments_enabled = enabled;
        let compatibility = Value::tuple([
            Value::Int(HANDSHAKE_SECRET_KEY), Value::Int(cfg.server.macho_version),
            Value::None, Value::None, Value::Int(cfg.server.boot_build), Value::None,
        ]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, address) = listener.accept().await.unwrap();
        let server_db = db.clone();
        let task = tokio::spawn(async move {
            run(Conn::new(stream, address), &cfg, &server_db, 1, Permit,
                Instant::now() + Duration::from_secs(5)).await
        });
        let mut peer = Conn::new(peer, listener.local_addr().unwrap());
        peer.recv().await.unwrap().expect("server compatibility tuple");
        peer.send(&compatibility).await.unwrap();
        peer.send(&Value::tuple([Value::Int(0), Value::None])).await.unwrap();
        assert_eq!(peer.recv().await.unwrap().unwrap().as_text().as_deref(), Some("OK CC"));
        peer.send(&Value::tuple([Value::str("challenge"), Value::dict([
            ("user_name", Value::str("configuration-capture")),
            ("user_password_hash", Value::str("fixture")),
        ])])).await.unwrap();
        assert_eq!(peer.recv().await.unwrap().unwrap().as_int(), Some(PASSWORD_VERSION));
        let challenge = peer.recv().await.unwrap().expect("signed server challenge");
        let response = &challenge.items().expect("server challenge tuple")[3];
        assert!(matches!(response, Value::Dict(_)));
        capture::assert_flags(response.get("config_vals").expect("login config_vals"), enabled);
        // This is the actual dictionary emitted by inner, not a reconstructed
        // handshake response around a Config DTO.
        capture::record("handshake::tests::daily_goals::login_config_advertises_daily_goal_switches",
            if enabled { "handshake-enabled" } else { "handshake-disabled" }, response);
        drop(peer);
        assert!(task.await.unwrap().unwrap().is_none());
    }
}
