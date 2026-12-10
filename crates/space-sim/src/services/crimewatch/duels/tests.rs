//! Real bound duel calls, durable acceptance identity and deadline regressions.
use super::*;
use crate::services::tests::fixture;

async fn rpc(c: &mut Client, method: &str, args: &[Value]) -> CallResult {
    super::super::crimewatch::dispatch(c, &Call { request: None,
        service: "crimewatch", method, args, kwargs: &Value::None,
        bound: true, bind_params: None,
    }).await.unwrap()
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn accepted_duel_is_mutual_and_replayed_or_declined_offers_do_not_count() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let station = sde.map.stations().find(|station| station.solar_system_id.is_some_and(|system| empire_system(&sde, system))).unwrap();
    let (station, system) = (station.station_id, station.solar_system_id.unwrap());
    let a_ship = fixture::create_ship(&db, infinity_core::consts::TYPE_CAPSULE, fixture::ShipLocation::Docked { station }, &[]).await.unwrap();
    let b_ship = fixture::create_ship(&db, infinity_core::consts::TYPE_CAPSULE, fixture::ShipLocation::Docked { station }, &[]).await.unwrap();
    let a = fixture::Fixture { account: a_ship.account, character: a_ship.character };
    let b = fixture::Fixture { account: b_ship.account, character: b_ship.character };
    let ships = [(a, a_ship.ship), (b, b_ship.ship)];
    let constellation = sde.map.system(system).unwrap().constellation_id.unwrap();
    let region = sde.map.system(system).unwrap().region_id.unwrap();
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        for (f, ship) in ships {
            infinity_storage::dao::characters::selection::set_ship(tx, f.character, ship).await?;
            infinity_storage::dao::characters::ship::location(tx, f.character, system, constellation, region).await?;
            assert!(infinity_storage::dao::characters::ship::relocate(tx, f.character, ship, None, system,
                Some(station), system, constellation, region).await?);
        }
        Ok::<_, infinity_storage::Error>(())
    }), |(), ()| async move { Ok(()) }).await.unwrap();
    let rows = fixture::capture_fixture_rows(&db, &[a, b], &[]).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let world = World::new(test_db.clone(), sde.clone(), 1);
        let cfg = Arc::new(infinity_config::Config::default());
        let hub = crate::chat::Hub::new(&cfg.chat.domain, test_db.clone(), world.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut clients = Vec::new();
        let mut peers = Vec::new();
        let mut receivers = Vec::new();
        for (f, ship) in ships {
            peers.push(tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap());
            let (stream, address) = listener.accept().await.unwrap();
            let login = crate::handshake::Login { user_id: f.account, user_name: "duel-test".into(), role: 0,
                client_id: f.account, session_id: f.account, language_id: "EN".into() };
            let mut c = Client::new(infinity_wire::conn::Conn::new(stream, address), cfg.clone(),
                test_db.clone(), sde.clone(), hub.clone(), world.clone(), login);
            c.session.apply(vec![("charid", Value::Int(f.character)), ("userid", Value::Int(f.account)),
                ("stationid", Value::Int(station)), ("solarsystemid2", Value::Int(system)), ("corpid", Value::Int(1))]);
            c.session.apply(vec![("shipid", Value::Int(ship))]);
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            world.register_pilot(f.character, tx);
            world.set_online_session(f.character, OnlineSession::from_session(&c.session));
            receivers.push(rx);
            clients.push(c);
        }
        assert!(rpc(&mut clients[0], "StartDuelChallenge", &[Value::Int(a.character)]).await.is_err());
        infinity_storage::dao::characters::contacts::set_blocked(&test_db, b.character, &[a.character], true).await.unwrap();
        assert!(rpc(&mut clients[0], "StartDuelChallenge", &[Value::Int(b.character)]).await.is_err());
        infinity_storage::dao::characters::contacts::set_blocked(&test_db, b.character, &[a.character], false).await.unwrap();
        rpc(&mut clients[0], "StartDuelChallenge", &[Value::Int(b.character)]).await.unwrap();
        let (_, invite) = receivers[1].recv().await.unwrap();
        let expires = invite[3].as_int().unwrap();
        let response = [Value::Int(a.character), Value::Int(expires), Value::Bool(false)];
        rpc(&mut clients[1], "RespondToDuelChallenge", &response).await.unwrap();
        let key = format!("duel:{}:{}:{expires}", a.character, b.character);
        assert!(crate::dao::progress::source(&test_db, "business", &key).await.unwrap().is_none());
        assert!(!retaliation_engagement(a.character, b.character, filetime_now()));
        rpc(&mut clients[1], "RespondToDuelChallenge", &[Value::Int(a.character), Value::Int(expires), Value::Bool(true)]).await.unwrap();
        assert!(!retaliation_engagement(a.character, b.character, filetime_now()));
        // Let the real offer timer expire; a late acceptance is not progress.
        rpc(&mut clients[0], "StartDuelChallenge", &[Value::Int(b.character)]).await.unwrap();
        let (_, invite) = receivers[1].recv().await.unwrap();
        let expired = invite[3].as_int().unwrap();
        sleep_until(expired).await;
        rpc(&mut clients[1], "RespondToDuelChallenge", &[Value::Int(a.character), Value::Int(expired), Value::Bool(true)]).await.unwrap();
        let expired_key = format!("duel:{}:{}:{expired}", a.character, b.character);
        assert!(crate::dao::progress::source(&test_db, "business", &expired_key).await.unwrap().is_none());
        assert!(!retaliation_engagement(a.character, b.character, filetime_now()));
        rpc(&mut clients[0], "StartDuelChallenge", &[Value::Int(b.character)]).await.unwrap();
        let (_, invite) = receivers[1].recv().await.unwrap();
        let expires = invite[3].as_int().unwrap();
        let response = [Value::Int(a.character), Value::Int(expires), Value::Bool(true)];
        rpc(&mut clients[1], "RespondToDuelChallenge", &response).await.unwrap();
        assert!(super::super::retaliation_allowed(a.character, b.character, filetime_now()));
        assert!(super::super::retaliation_allowed(b.character, a.character, filetime_now()));
        assert!(!super::super::retaliation_allowed(a.character, b.character + 1, filetime_now()));
        let key = format!("duel:{}:{}:{expires}", a.character, b.character);
        let committed = crate::dao::progress::source(&test_db, "business", &key).await.unwrap().unwrap();
        assert_eq!(committed.kind, "DuelAccepted");
        rpc(&mut clients[1], "RespondToDuelChallenge", &response).await.unwrap();
        assert_eq!(crate::dao::progress::source(&test_db, "business", &key).await.unwrap().unwrap().event_id, committed.event_id);
        assert!(rpc(&mut clients[0], "StartDuelChallenge", &[Value::Int(b.character)]).await.is_err());
        // Reconnect does not recreate a duel or extend its legal deadline.
        let until = state().engagements[&(a.character, b.character)];
        world.unregister_pilot_generation(b.character, Some(b.account));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        world.register_pilot(b.character, tx);
        clients[1].session.sid += 1;
        world.set_online_session(b.character, OnlineSession::from_session(&clients[1].session));
        let states = rpc(&mut clients[1], "GetClientStates", &[]).await.unwrap();
        assert_eq!(states.items().unwrap()[1], Value::Dict(vec![(Value::Int(a.character), Value::Int(until))]));
        assert_eq!(state().engagements[&(a.character, b.character)], until);
        assert!(expire(&mut state(), a.character, b.character, until));
        assert!(!super::super::retaliation_allowed(a.character, b.character, until));
        assert!(!super::super::retaliation_allowed(b.character, a.character, until));
        world.unregister_pilot_generation(a.character, Some(a.account));
        world.unregister_pilot_generation(b.character, Some(clients[1].session.sid));
    }).await;
    fixture::cleanup_ship(&db, None, a_ship).await.unwrap();
    fixture::cleanup_ship(&db, None, b_ship).await.unwrap();
    fixture::assert_fixture_removed(&db, &rows).await.unwrap();
    result.unwrap();
}

#[test]
fn engagement_timeout_waits_for_the_latest_mutual_deadline() {
    let mut st = State::default();
    st.engagements.insert((1, 2), 10);
    st.engagements.insert((2, 1), 10);
    assert!(!expire(&mut st, 1, 2, 9));
    st.engagements.insert((1, 2), 20);
    st.engagements.insert((2, 1), 20);
    assert!(!expire(&mut st, 1, 2, 10));
    assert!(expire(&mut st, 1, 2, 20));
    assert!(st.engagements.is_empty());
    assert!(!expire(&mut st, 1, 2, 20));
}
