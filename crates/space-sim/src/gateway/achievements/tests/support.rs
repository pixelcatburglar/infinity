//! Real gateway flow support and optional native-consumer capture.
use prost::Message;
use prost_reflect::{DynamicMessage, ReflectMessage, Value as PV};
use crate::{gateway::{Gateway, message::{child, message, named, set}, requests::handle_request, tests::{envelope, decode_notice}}, services::tests::fixture};
use infinity_core::{consts::ROLE_QA, session::OnlineSession};

pub(super) fn hex(bytes: &[u8]) -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() }
pub(super) fn capture(record: serde_json::Value) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("INFINITY_ACHIEVEMENT_CAPTURE") {
        let mut file = std::fs::OpenOptions::new().append(true).create(true).open(path).unwrap();
        writeln!(file, "{record}").unwrap();
    }
}
pub(super) fn online(gateway: &Gateway, owner: fixture::Fixture, station: Option<i64>) -> tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)> {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    gateway.world.register_pilot(owner.character, sender);
    gateway.world.set_online_session(owner.character, Some(OnlineSession { corp_account_key: None,
        character_id: owner.character, user_id: Some(owner.account), session_id: owner.character,
        ship_id: None, station_id: station, system_id: None, corporation_id: None,
        alliance_id: None, faction_id: None, fleet_id: None, role: ROLE_QA, corporation_role: 0,
    }));
    receiver
}
pub(super) fn uuid_request(name: &str, field: &str, id: &crate::services::achievements::Uuid) -> DynamicMessage {
    let mut request = named(name).unwrap();
    super::super::wire::put_uuid(&mut request, field, id).unwrap();
    request
}
pub(super) fn claim_request(source: crate::services::achievements::RewardSource, category_ui: bool) -> DynamicMessage {
    use crate::services::achievements::RewardSource;
    let mut request = named("eve_public.achievement.reward.api.ClaimRequest").unwrap();
    let (field, id_field, id, milestone) = match source {
        RewardSource::Achievement { achievement, milestone } => ("achievement_source", "achievement", achievement, milestone),
        RewardSource::Category { category, milestone } if category_ui => ("achievement_source", "achievement", category, milestone),
        RewardSource::Category { category, milestone } => ("category_source", "category", category, milestone),
    };
    let mut value = child(&request.descriptor(), field).unwrap();
    super::super::wire::put_uuid(&mut value, id_field, &id).unwrap();
    super::super::wire::put_uuid(&mut value, "milestone", &milestone).unwrap();
    set(&mut request, field, PV::Message(value)).unwrap();
    request
}
pub(super) async fn call(gateway: &Gateway, owner: fixture::Fixture, id: &str, request: &DynamicMessage, status: u32, expected: serde_json::Value) -> DynamicMessage {
    let mut req = envelope(request, owner.account, owner.character, vec![31; infinity_core::consts::UUID_LEN]);
    req.application_instance_uuid = vec![31; infinity_core::consts::UUID_LEN];
    let lease = gateway.notice_hub.lease([31; infinity_core::consts::UUID_LEN]);
    let response = handle_request(gateway, req, Some(&lease)).await;
    capture(serde_json::json!({"id":id,"kind":"response","request":request.descriptor().full_name(),"request_bytes":hex(&request.encode_to_vec()),"bytes":hex(&response.encode_to_vec()),"expected":expected}));
    assert_eq!(response.status_code, status, "{id}");
    let payload = response.payload.expect("typed response on success and refusal");
    DynamicMessage::decode(message(payload.type_url.rsplit('/').next().unwrap()).unwrap(), payload.value.as_slice()).unwrap()
}
pub(super) fn notices(stream: &mut crate::gateway::notices::registry::Registration, character: i64, prefix: &str) -> Vec<DynamicMessage> {
    let mut notices = Vec::new();
    while let Ok(frame) = stream.rx.try_recv() {
        let (_, payload) = decode_notice(&frame);
        capture(serde_json::json!({"id":format!("{prefix}-{}",notices.len()),"kind":"notice","bytes":hex(&frame),"recipient_application":hex(&[31; infinity_core::consts::UUID_LEN]),"recipient_character":character}));
        notices.push(payload);
    }
    notices
}

pub(super) async fn pending(gateway: &Gateway, character: i64) -> Vec<crate::progress::DeliveryKey> {
    let consumer_key=crate::services::achievements::progress::registration().consumer_key;
    gateway.db.query("SELECT event_id::text AS event_id FROM game.progress_events WHERE subject_character_id=$1 AND kind IN ('Jumped','StargateJumped') ORDER BY recorded_at,event_id",&[&character]).await.unwrap().into_iter()
        .map(|row|crate::progress::DeliveryKey{consumer_key:consumer_key.into(),event_id:row.get("event_id")}).collect()
}
pub(super) fn after_trip(gateway: &Gateway, owner: fixture::Fixture, ship: i64, system: i64) -> tokio::sync::mpsc::UnboundedReceiver<(String, Vec<marshal::Value>)> {
    let receiver=online(gateway,owner,None);
    let mut session=gateway.world.online_session(owner.character).unwrap();
    session.ship_id=Some(ship);
    session.system_id=Some(system);
    gateway.world.set_online_session(owner.character,Some(session));
    receiver
}
pub(super) async fn apply(gateway: &Gateway, key: crate::progress::DeliveryKey) -> crate::progress::ApplyOutcome {
    let registration = crate::services::achievements::progress::registration();
    let sde=gateway.world.sde().clone();
    let world=gateway.world.clone();
    gateway.db.transaction(
        |tx, outbox: &mut crate::db::outbox::Outbox| {
            let key = key.clone();
            let sde=sde.clone();
            Box::pin(async move {
                crate::progress::apply_once_tx(tx, outbox, &sde, &registration, key, None, crate::progress::ClaimMode::Blocking).await
            })
        },
        |value, outbox| async move { crate::db::outbox::dispatch_world(value, outbox, &world).map_err(crate::progress::ApplyError::Call) },
    ).await.unwrap()
}

#[derive(Debug, PartialEq)]
pub(super) struct Assets {
    pub cents: i128,
    pub points: i64,
    pub items: Vec<(i32, i64, i64, i32)>,
    pub titles: Vec<Vec<u8>>,
}
pub(super) async fn assets(gateway: &Gateway, character: i64) -> Assets {
    use infinity_storage::dao::{wallets::characters, characters::attributes, character_titles};
    let cents = characters::balance(&gateway.db,character).await.unwrap().cents();
    let points = attributes::free_points(&gateway.db,character).await.unwrap();
    let items = gateway.db.query("SELECT type_id,quantity,location_id,flag_id FROM game.items WHERE owner_id=$1 ORDER BY item_id",&[&character]).await.unwrap().into_iter()
        .map(|row|(row.get("type_id"),row.get("quantity"),row.get("location_id"),row.get("flag_id"))).collect();
    let titles = character_titles::owned(&gateway.db,character,None,i64::MAX).await.unwrap().into_iter().map(|row|row.title_id).collect();
    Assets {cents,points,items,titles}
}
