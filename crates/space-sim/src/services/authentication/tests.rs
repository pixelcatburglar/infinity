//! Real root-dispatch language changes and the production login-to-session rebuild.
use super::*;
use expiry_language_capture::Capture;
use infinity_service::call::{CallError, CallResult};
use serde_json::json;
use std::sync::Arc;

#[path = "../tests/expiry_language_capture.rs"]
mod expiry_language_capture;

async fn connected(user_id: i64) -> (Client, tokio::net::TcpStream) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let login = crate::handshake::Login {
        user_id, user_name: "test".into(), role: 0, client_id: 1,
        session_id: 1, language_id: "EN".into(),
    };
    let (_, peer, client) = crate::services::tests::connected_client(
        db, sde, world, Arc::new(infinity_config::Config::default()), login,
    ).await;
    (client, peer)
}

async fn request(
    capture: &mut Option<Capture>, client: &mut Client, id: &str,
    args: Vec<Value>, kwargs: Vec<(Value, Value)>,
) -> CallResult {
    if let Some(capture) = capture {
        capture.dispatch(client, id, "authentication", "SetLanguageID", args, kwargs, false, None).await
    } else {
        let kwargs = Value::Dict(kwargs);
        crate::services::dispatch(client, &Call {
            request: None, service: "authentication", method: "SetLanguageID",
            args: &args, kwargs: &kwargs, bound: false, bind_params: None,
        }).await
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn language_change_survives_real_session_rebuild() {
    let expected_language = "DE";
    let mut capture = Capture::new("language_rebuild", vec![json!({
        "id": "set-language", "expected": null, "error": null,
        "initial_language_id": "EN", "language_id": expected_language,
        "rebuilt_language_id": expected_language,
    })]);
    let (mut client, _peer) = connected(76_401).await;
    assert_eq!(client.login.language_id, "EN");
    let reply = request(&mut capture, &mut client, "set-language", vec![Value::str("dE")], vec![]).await.unwrap();
    assert_eq!(reply, Value::None);
    assert_eq!(marshal::loads(&marshal::dumps(&reply)).unwrap(), Value::None);
    assert_eq!(client.login.language_id, expected_language);
    let language = client.session.get("languageID").as_text().unwrap().into_owned();
    assert_eq!(language, expected_language);
    assert_eq!(client.outbox.len(), 1, "the real session change must be queued");
    assert_eq!(client.outbox[0].command, infinity_wire::macho::cmd::SESSIONCHANGENOTIFICATION);

    // Client::new discards the old Session. Client::run must repopulate language
    // from the mutated Login itself, not from a test-authored Session::apply.
    let user_id = client.login.user_id;
    let (_, mut peer, rebuilt) = crate::services::tests::connected_client(
        client.db.clone(), client.sde.clone(), client.world.clone(), client.cfg.clone(), client.login,
    ).await;
    assert_eq!(rebuilt.session.get("languageID"), &Value::None);
    let mut registration = crate::live_sessions::register(user_id, false).unwrap();
    registration.wait_for_predecessor().await;
    let run = rebuilt.run(registration);
    let frame = tokio::time::timeout(std::time::Duration::from_secs(5), infinity_wire::framing::read_frame(&mut peer))
        .await.unwrap().unwrap().unwrap();
    let packet = infinity_wire::macho::Packet::from_value(&marshal::loads(&frame.payload).unwrap()).unwrap();
    assert_eq!(packet.command, infinity_wire::macho::cmd::SESSIONCHANGENOTIFICATION);
    let changes = &packet.body[1].items().unwrap()[1];
    let rebuilt_language = changes.get("languageID").unwrap().items().unwrap()[1].as_text().unwrap().into_owned();
    drop(peer);
    tokio::time::timeout(std::time::Duration::from_secs(5), run).await.unwrap().unwrap();
    assert_eq!(rebuilt_language, expected_language);
    if let Some(mut capture) = capture {
        capture.facts("set-language", json!({
            "language_id": language, "rebuilt_language_id": rebuilt_language,
            "rebuilt_session_hex": infinity_core::hash::hex_bytes(&frame.payload),
        }));
        capture.finish();
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn language_rejects_unauthenticated_and_malformed_requests_without_changes() {
    let cases = vec![
        ("unauthenticated", 0, vec![Value::str("DE")], vec![], messages::authentication::AUTH),
        ("missing-language", 76_402, vec![], vec![], messages::authentication::INVALID),
        ("non-string", 76_402, vec![Value::Int(1)], vec![], messages::authentication::INVALID),
        ("empty-language", 76_402, vec![Value::str("")], vec![], messages::authentication::INVALID),
        ("control-character", 76_402, vec![Value::str("EN\n")], vec![], messages::authentication::INVALID),
        ("non-ascii", 76_402, vec![Value::unicode("\u{4e2d}\u{6587}")], vec![], messages::authentication::INVALID),
        ("too-short", 76_402, vec![Value::str("E")], vec![], messages::authentication::INVALID),
        ("too-long", 76_402, vec![Value::str("ABCDEFGHI")], vec![], messages::authentication::INVALID),
        ("extra-position", 76_402, vec![Value::str("DE"), Value::str("EN")], vec![], messages::authentication::INVALID),
        ("extra-keyword", 76_402, vec![Value::str("DE")], vec![(Value::str("languageID"), Value::str("DE"))], messages::authentication::INVALID),
    ];
    let mut capture = Capture::new("language_rejections", cases.iter().map(|(id, _, _, _, _)| json!({
        "id": id, "expected": null, "error": {"kind": "UserError", "message": messages::MSG_CUSTOM_NOTIFY},
        "language_id": "EN",
    })).collect());
    let (mut client, _peer) = connected(76_402).await;
    let before: Vec<_> = client.session.attributes().map(|(key, value)| (key.to_owned(), value.clone())).collect();
    for (id, user_id, args, kwargs, text) in cases {
        client.login.user_id = user_id;
        let error = request(&mut capture, &mut client, id, args, kwargs).await.unwrap_err();
        let CallError::User { msg, dict } = error else { panic!("expected language refusal for {id}") };
        assert_eq!(msg, messages::MSG_CUSTOM_NOTIFY);
        assert_eq!(dict, vec![("notify".into(), Value::unicode(text))]);
        assert_eq!(client.login.language_id, "EN");
        assert_eq!(client.session.attributes().map(|(key, value)| (key.to_owned(), value.clone())).collect::<Vec<_>>(), before);
        assert!(client.outbox.is_empty(), "refusal must not notify a language change");
        if let Some(capture) = &mut capture { capture.facts(id, json!({"language_id": client.login.language_id})); }
    }
    if let Some(capture) = capture { capture.finish(); }
}
