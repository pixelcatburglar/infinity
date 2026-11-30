//! Real accepted sockets use the runtime handshake and host admission policy.
//! These tests require an initialized dedicated database; schema and runtime
//! fixture initialization remain with the executable that owns those fixtures.

use crate::admission::{Admission, Permit};
use infinity_config::Config;
use infinity_space_sim::{db::Db, handshake, live_sessions};
use infinity_wire::conn::Conn;
use marshal::Value;
use std::{sync::Arc, time::{Duration, Instant}};
use tokio::net::{TcpListener, TcpStream};

/// GPS compatibility secret sent by GPSTransport.HandleClientAuthentication.
const HANDSHAKE_SECRET_KEY: i64 = 170472;

async fn database() -> Db {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| { infinity_config::init_game(Config::default().game_config()).unwrap(); });
    Db::connect(&infinity_config::deployment::DatabaseConfig {
        url: std::env::var("INFINITY_TEST_DATABASE_URL").expect("dedicated initialized test database required"),
        schema_on_start: false, schema_downgrade_guard: false, ..Default::default()
    }).await.unwrap()
}

/// Accept a real loopback connection and hold the sole pending-admission slot.
async fn accepted() -> (TcpListener, TcpStream, Conn, std::net::SocketAddr, Arc<Admission>, Permit) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (stream, addr) = listener.accept().await.unwrap();
    let gate = Admission::new(1, 1);
    let permit = gate.try_acquire(addr.ip()).unwrap();
    (listener, peer, Conn::new(stream, addr), addr, gate, permit)
}

fn compatibility(cfg: &Config) -> Value {
    Value::tuple([Value::Int(HANDSHAKE_SECRET_KEY), Value::Int(cfg.server.macho_version), Value::None, Value::None, Value::Int(cfg.server.boot_build), Value::None])
}

#[tokio::test]
#[ignore = "requires dedicated initialized INFINITY_TEST_DATABASE_URL and external listener flock"]
async fn qc_probes_do_not_extend_the_deadline() {
    let db = database().await;
    let (_listener, mut peer, conn, addr, gate, permit) = accepted().await;
    let deadline = Instant::now() + Duration::from_millis(700);
    let task = tokio::spawn(async move {
        handshake::run(conn, &Config::default(), &db, 2, permit, deadline).await
    });
    let compat = marshal::dumps(&compatibility(&Config::default()));
    let qc = marshal::dumps(&Value::tuple([Value::None, Value::str("QC")]));
    infinity_wire::framing::read_frame(&mut peer).await.unwrap().expect("handshake tuple");
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        infinity_wire::framing::write_frame(&mut peer, &compat).await.unwrap();
        infinity_wire::framing::write_frame(&mut peer, &qc).await.unwrap();
        let reply = infinity_wire::framing::read_frame(&mut peer).await.unwrap().expect("queue position reply");
        assert!(matches!(marshal::loads(&reply.payload), Ok(Value::Int(1))));
        infinity_wire::framing::read_frame(&mut peer).await.unwrap().expect("renewed handshake tuple");
    }
    while infinity_wire::framing::read_frame(&mut peer).await.unwrap().is_some() {}
    let observed = Instant::now();
    assert!(observed >= deadline && observed <= deadline + Duration::from_millis(150), "a probe renewed the deadline");
    assert!(matches!(task.await.unwrap(), Ok(None)));
    assert!(gate.try_acquire(addr.ip()).is_some(), "pending slot released");
}

/// Exercise takeover through all four real GPS steps, not a private State fixture.
#[tokio::test]
#[ignore = "requires dedicated initialized INFINITY_TEST_DATABASE_URL and external listener flock"]
async fn cancelled_handshake_closes_socket_then_releases_registration_and_slot() {
    let db = database().await;
    let name = format!("handshake-cleanup-{}", handshake::random_u64());
    let account = infinity_storage::dao::accounts::authentication::register(
        &db, &name, b"fixture", infinity_core::consts::ROLE_PLAYER_LOGIN, 0,
    ).await.unwrap().user_id;
    let scenario = tokio::spawn(async move {
        let mut predecessor = live_sessions::register(account, true).unwrap();
        let (_listener, peer, conn, addr, gate, permit) = accepted().await;
        let cfg = Config::default();
        let compat = compatibility(&cfg);
        let deadline = Instant::now() + Duration::from_secs(5);
        let task = tokio::spawn(async move { handshake::run(conn, &cfg, &db, 2, permit, deadline).await });
        let mut peer = Conn::new(peer, addr);
        peer.recv().await.unwrap().expect("handshake tuple");
        peer.send(&compat).await.unwrap();
        peer.send(&Value::tuple([Value::Int(0), Value::None])).await.unwrap();
        assert_eq!(peer.recv().await.unwrap().unwrap().as_text().as_deref(), Some("OK CC"));
        peer.send(&Value::tuple([Value::str("challenge"), Value::dict([
            ("user_name", Value::str(name)), ("user_password_hash", Value::str(b"fixture".to_vec())),
        ])])).await.unwrap();
        assert_eq!(peer.recv().await.unwrap().unwrap().as_int(), Some(2));
        peer.recv().await.unwrap().expect("server challenge");
        peer.send(&Value::tuple([Value::None, Value::str(""), Value::None])).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), predecessor.cancelled()).await.unwrap();
        assert!(predecessor.is_replaced());
        // The handshake must not acknowledge until the old owner has cleaned up.
        assert!(tokio::time::timeout(Duration::from_millis(50), peer.recv()).await.is_err());
        let mut successor = live_sessions::register(account, true).unwrap();
        task.abort();
        assert!(matches!(task.await, Err(error) if error.is_cancelled()));
        assert!(tokio::time::timeout(Duration::from_secs(5), peer.recv()).await.unwrap().unwrap().is_none(), "socket closes without final acknowledgement");
        assert!(gate.try_acquire(addr.ip()).is_some(), "pending slot released");
        assert!(tokio::time::timeout(Duration::from_millis(50), successor.wait_for_predecessor()).await.is_err(), "cancelled pending owner retains predecessor ordering");
        drop(predecessor);
        tokio::time::timeout(Duration::from_secs(5), successor.wait_for_predecessor()).await.unwrap();
    });
    let result = scenario.await;
    let db = database().await;
    db.execute("DELETE FROM game.accounts WHERE user_id = $1", &[&account]).await.unwrap();
    if let Err(error) = result { std::panic::resume_unwind(error.into_panic()); }
}
