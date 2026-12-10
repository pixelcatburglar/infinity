//! Real player/GM gateway scenarios. Run each exact scenario in its own process
//! with CONFIG selecting the deployment's required scripts and retained archive.
use std::sync::Arc;
use prost::{Message};
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use infinity_content::character_titles::TitleId;
use infinity_core::{consts::{ROLE_GML, ROLE_QA}, session::OnlineSession};
use crate::{gateway::{Gateway, message::{child, identifier, message, msg_field, named, set}, requests::handle_request, tests::{envelope, decode_notice}}, services::tests::fixture};

const OWNED: &str = "eve_public.cosmetic.character.title.api.GetOwnedRequest";
const EQUIPPED: &str = "eve_public.cosmetic.character.title.api.GetEquippedForCharacterRequest";
const EQUIP: &str = "eve_public.cosmetic.character.title.api.EquipRequest";
const UNEQUIP: &str = "eve_public.cosmetic.character.title.api.UnequipRequest";
const GRANT: &str = "eve_public.cosmetic.character.title.api.admin.GrantRequest";
const REVOKE: &str = "eve_public.cosmetic.character.title.api.admin.RevokeRequest";

fn isolated(name: &str) -> bool {
    if std::env::var_os("INFINITY_TITLE_SCENARIO_CHILD").is_some() { return false; }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env("INFINITY_TITLE_SCENARIO_CHILD", "1").status().unwrap();
    assert!(status.success());
    true
}
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() }
fn capture(record: serde_json::Value) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("INFINITY_TITLE_CAPTURE") {
        let mut file = std::fs::OpenOptions::new().append(true).create(true).open(path).unwrap();
        writeln!(file, "{record}").unwrap();
    }
}
async fn gateway() -> Arc<Gateway> {
    let config = infinity_config::Config::load(crate::progress::mining_record_size()).expect("real deployment CONFIG with required content");
    crate::tests::init_config_with(config.game_config());
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    crate::lua::initialize_content(&config.lua, &db, &sde).await.unwrap();
    let hub = crate::chat::Hub::new(&config.chat.domain, db.clone(), world.clone());
    crate::lua::start(&config, &db, &sde, &world, &hub).await.unwrap();
    let catalogue: Vec<_> = sde.character_titles.iter().map(|(id, name)| serde_json::json!({"id":hex(id), "name":name})).collect();
    let file = infinity_content::retail::cdn("titles").unwrap();
    capture(serde_json::json!({"kind":"catalogue", "bytes":hex(file.data), "titles":catalogue, "version":sde.character_titles.checkpoint_metadata().version, "crc":sde.character_titles.checkpoint_metadata().crc}));
    Gateway::new(db, world, Arc::new(config))
}
fn online(gateway: &Gateway, owner: fixture::Fixture, role: i64) -> tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)> {
    // Notification channel lifetime, not fabricated authority: the gateway also
    // checks the persisted account role inside its real transaction.
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    gateway.world.register_pilot(owner.character, sender);
    gateway.world.set_online_session(owner.character, Some(OnlineSession { corp_account_key: None,
        character_id: owner.character, user_id: Some(owner.account), session_id: owner.character,
        ship_id: None, station_id: None, system_id: None, corporation_id: None,
        alliance_id: None, faction_id: None, fleet_id: None, role, corporation_role: 0,
    }));
    receiver
}
fn title_request(name: &str, title: &TitleId) -> DynamicMessage {
    let mut req = named(name).unwrap();
    super::wire::put_title(&mut req, if name == GRANT || name == REVOKE { "id" } else { "title" }, title).unwrap();
    req
}
fn equipped_request(character: i64) -> DynamicMessage {
    let mut req = named(EQUIPPED).unwrap();
    let id = identifier(&req.descriptor(), "character", PV::U32(u32::try_from(character).unwrap())).unwrap();
    set(&mut req, "character", PV::Message(id)).unwrap();
    req
}
fn owned_request(size: u32, token: &str) -> DynamicMessage {
    let mut req = named(OWNED).unwrap();
    let mut page = child(&req.descriptor(), "page").unwrap();
    set(&mut page, "size", PV::U32(size)).unwrap();
    set(&mut page, "token", PV::String(token.into())).unwrap();
    set(&mut req, "page", PV::Message(page)).unwrap();
    req
}
async fn call(gateway: &Gateway, owner: fixture::Fixture, application: u8, request: &DynamicMessage, status: u32) -> Option<DynamicMessage> {
    let mut req = envelope(request, owner.account, owner.character, vec![application; 16]);
    req.application_instance_uuid = vec![application; 16];
    let lease = gateway.notice_hub.lease([application; 16]);
    let response = handle_request(gateway, req, Some(&lease)).await;
    capture(serde_json::json!({"kind":"response", "request":request.descriptor().full_name(), "request_bytes":hex(&request.encode_to_vec()), "bytes":hex(&response.encode_to_vec())}));
    assert_eq!(response.status_code, status, "{}", request.descriptor().full_name());
    response.payload.map(|any| DynamicMessage::decode(message(any.type_url.rsplit('/').next().unwrap()).unwrap(), any.value.as_slice()).unwrap())
}
fn title_ids(response: &DynamicMessage) -> Vec<TitleId> {
    response.get_field_by_name("titles").unwrap().as_list().unwrap().iter().map(|value| {
        value.as_message().unwrap().get_field_by_name("uuid").unwrap().as_bytes().unwrap().as_ref().try_into().unwrap()
    }).collect()
}
fn next(response: &DynamicMessage) -> String { super::super::message::str_field(&msg_field(response, "next_page").unwrap(), "token") }
fn notice(stream: &mut super::super::notices::registry::Registration, suffix: &str, application: u8, character: i64) -> DynamicMessage {
    use infinity_wire::protocol::target_group::Target;
    let frame = stream.rx.try_recv().expect("committed notice delivered");
    let (envelope, payload) = decode_notice(&frame);
    let target = envelope.target_group.unwrap().target.unwrap();
    assert!(target == Target::Character(u32::try_from(character).unwrap()) || target == Target::ApplicationInstanceUuid(vec![application; 16]), "recipient must pass the original client's target validation");
    assert!(payload.descriptor().full_name().ends_with(suffix), "{}", payload.descriptor().full_name());
    capture(serde_json::json!({"kind":"notice", "bytes":hex(&frame), "recipient_application":hex(&[application; 16]), "recipient_character":character}));
    payload
}
async fn cleanup(gateway: &Gateway, owners: &[fixture::Fixture]) {
    for owner in owners {
        gateway.world.unregister_pilot_generation(owner.character, None);
        fixture::cleanup(&gateway.db, *owner).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires initialized dedicated SDE database and real CONFIG/retained packages"]
async fn titles_gateway_ownership_equipment_and_observer_notices() {
    if isolated("gateway::character_titles::tests::titles_gateway_ownership_equipment_and_observer_notices") { return; }
    let gateway = gateway().await;
    let owner = fixture::create(&gateway.db).await.unwrap();
    let viewer = fixture::create(&gateway.db).await.unwrap();
    let stranger = fixture::create(&gateway.db).await.unwrap();
    let _owner_rx = online(&gateway, owner, ROLE_GML | ROLE_QA);
    let _viewer_rx = online(&gateway, viewer, 0);
    let _stranger_rx = online(&gateway, stranger, 0);
    let mut owner_stream = crate::gateway::tests::notice_stream(&gateway.world, [11; 16], owner.character, 32);
    let mut viewer_stream = crate::gateway::tests::notice_stream(&gateway.world, [12; 16], viewer.character, 32);
    let mut stranger_stream = crate::gateway::tests::notice_stream(&gateway.world, [13; 16], stranger.character, 32);
    let title = *gateway.world.sde().character_titles.iter().next().expect("retail title").0;
    let result = crate::tests::catch_scenario(async {
        let empty = call(&gateway, viewer, 12, &equipped_request(owner.character), 200).await.unwrap();
        assert_eq!(empty.get_field_by_name("no_title").unwrap().as_bool(), Some(true));
        assert!(!empty.has_field_by_name("title"));
        call(&gateway, owner, 11, &title_request(EQUIP, &title), 403).await;
        // Trusted session alone cannot grant; then use a real persisted GM account.
        call(&gateway, owner, 11, &title_request(GRANT, &title), 403).await;
        gateway.db.execute("UPDATE game.accounts SET role = $2 WHERE user_id = $1", &[&owner.account, &(ROLE_GML | ROLE_QA)]).await.unwrap();
        let grant = title_request(GRANT, &title);
        let (a, b) = tokio::join!(call(&gateway, owner, 11, &grant, 200), call(&gateway, owner, 11, &grant, 200));
        a.unwrap(); b.unwrap();
        let granted = notice(&mut owner_stream, ".GrantedNotice", 11, owner.character);
        assert_eq!(super::wire::title(&granted, "title"), Some(title));
        assert!(owner_stream.rx.try_recv().is_err(), "duplicate grant must not notify twice");
        assert!(viewer_stream.rx.try_recv().is_err(), "ownership is private");
        let owned = call(&gateway, owner, 11, &named(OWNED).unwrap(), 200).await.unwrap();
        assert_eq!(title_ids(&owned), vec![title]);
        notice(&mut owner_stream, ".CheckVersionNotice", 11, owner.character);
        let still_empty = call(&gateway, viewer, 12, &equipped_request(owner.character), 200).await.unwrap();
        assert!(still_empty.has_field_by_name("no_title"), "grant never auto-equips");
        call(&gateway, owner, 11, &title_request(EQUIP, &title), 200).await;
        for (stream, app, recipient) in [(&mut owner_stream, 11, owner.character), (&mut viewer_stream, 12, viewer.character)] {
            let set = notice(stream, ".SetNotice", app, recipient);
            assert_eq!(super::wire::title(&set, "title"), Some(title));
            assert!(!set.has_field_by_name("no_title"));
        }
        let other = call(&gateway, viewer, 12, &equipped_request(owner.character), 200).await.unwrap();
        assert_eq!(super::wire::title(&other, "title"), Some(title));
        let restored = Gateway::new(gateway.db.clone(), crate::space::World::new(gateway.db.clone(), gateway.world.sde().clone(), 1), gateway.config.clone());
        let persisted = call(&restored, viewer, 14, &equipped_request(owner.character), 200).await.unwrap();
        assert_eq!(super::wire::title(&persisted, "title"), Some(title));
        let persisted = call(&restored, owner, 14, &named(OWNED).unwrap(), 200).await.unwrap();
        assert_eq!(title_ids(&persisted), vec![title]);
        call(&gateway, viewer, 12, &title_request(EQUIP, &title), 403).await;
        call(&gateway, viewer, 12, &title_request(GRANT, &title), 403).await;
        let own = call(&gateway, viewer, 12, &named(OWNED).unwrap(), 200).await.unwrap();
        assert!(title_ids(&own).is_empty(), "public target must not rebind caller identity");
        notice(&mut viewer_stream, ".CheckVersionNotice", 12, viewer.character);
        call(&gateway, owner, 11, &title_request(REVOKE, &title), 200).await;
        notice(&mut owner_stream, ".RevokedNotice", 11, owner.character);
        for (stream, app, recipient) in [(&mut owner_stream, 11, owner.character), (&mut viewer_stream, 12, viewer.character)] {
            let set = notice(stream, ".SetNotice", app, recipient);
            assert!(set.has_field_by_name("no_title"));
            assert!(!set.has_field_by_name("title"));
        }
        let empty = call(&gateway, viewer, 12, &equipped_request(owner.character), 200).await.unwrap();
        assert!(empty.has_field_by_name("no_title"));
        call(&gateway, owner, 11, &title_request(EQUIP, &title), 403).await;
        assert!(stranger_stream.rx.try_recv().is_err(), "no system-wide title broadcast");
        // Reconnect from durable rows, not any prior gateway cache.
        let restored = Gateway::new(gateway.db.clone(), crate::space::World::new(gateway.db.clone(), gateway.world.sde().clone(), 1), gateway.config.clone());
        let owned = call(&restored, owner, 14, &named(OWNED).unwrap(), 200).await.unwrap();
        assert!(title_ids(&owned).is_empty());
    }).await;
    cleanup(&gateway, &[owner, viewer, stranger]).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires initialized dedicated SDE database and real CONFIG/retained packages"]
async fn titles_gateway_pagination_unequip_and_role_refusal() {
    if isolated("gateway::character_titles::tests::titles_gateway_pagination_unequip_and_role_refusal") { return; }
    let gateway = gateway().await;
    let owner = fixture::create(&gateway.db).await.unwrap();
    let other = fixture::create(&gateway.db).await.unwrap();
    let _owner_rx = online(&gateway, owner, ROLE_GML | ROLE_QA);
    let _other_rx = online(&gateway, other, 0);
    gateway.db.execute("UPDATE game.accounts SET role = $2 WHERE user_id = $1", &[&owner.account, &(ROLE_GML | ROLE_QA)]).await.unwrap();
    let titles: Vec<TitleId> = gateway.world.sde().character_titles.iter().take(3).map(|(id, _)| *id).collect();
    assert_eq!(titles.len(), 3, "retail catalogue must provide a multi-page sample");
    let result = crate::tests::catch_scenario(async {
        for title in titles.iter().rev() { call(&gateway, owner, 21, &title_request(GRANT, title), 200).await; }
        let first = call(&gateway, owner, 21, &owned_request(1, ""), 200).await.unwrap();
        assert_eq!(title_ids(&first), titles[..1]);
        let token = next(&first);
        assert!(!token.is_empty());
        call(&gateway, other, 22, &owned_request(1, &token), 400).await;
        // Removing the preceding row cannot shift the keyset and skip a title.
        call(&gateway, owner, 21, &title_request(REVOKE, &titles[0]), 200).await;
        let second = call(&gateway, owner, 21, &owned_request(1, &token), 200).await.unwrap();
        assert_eq!(title_ids(&second), titles[1..2]);
        let third = call(&gateway, owner, 21, &owned_request(1, &next(&second)), 200).await.unwrap();
        assert_eq!(title_ids(&third), titles[2..]);
        assert!(next(&third).is_empty());
        call(&gateway, owner, 21, &title_request(EQUIP, &titles[1]), 200).await;
        call(&gateway, owner, 21, &named(UNEQUIP).unwrap(), 200).await;
        let empty = call(&gateway, other, 22, &equipped_request(owner.character), 200).await.unwrap();
        assert!(empty.has_field_by_name("no_title"));
        let owned = call(&gateway, owner, 21, &named(OWNED).unwrap(), 200).await.unwrap();
        assert_eq!(title_ids(&owned), titles[1..]);
        // A downgraded session is refused even if its account is still GM.
        let mut session = gateway.world.online_session(owner.character).unwrap();
        session.role = 0;
        gateway.world.set_online_session(owner.character, Some(session));
        call(&gateway, owner, 21, &title_request(REVOKE, &titles[1]), 403).await;
        let forged = envelope(&title_request(GRANT, &titles[0]), other.account, owner.character, vec![23; 16]);
        assert_eq!(handle_request(&gateway, forged, None).await.status_code, 403);
    }).await;
    cleanup(&gateway, &[owner, other]).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
