#[cfg(any(feature = "tests-social", feature = "tests-ships", feature = "tests-content", feature = "tests-space", feature = "tests-lua", feature = "tests-gateway", feature = "tests-economy"))]
use super::*;
use infinity_wire::protocol;

#[cfg(feature = "tests-gateway")]
#[test]
fn embedded_descriptors_validate() {
    validate().expect("embedded gateway descriptors must satisfy startup validation");
}

#[cfg(feature = "tests-gateway")]
pub(super) async fn gateway() -> Arc<Gateway> {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = World::new(db.clone(), sde.clone(), 1);
    Gateway::new(db, world, Arc::new(Config::default()))
}

#[cfg(any(feature = "tests-social", feature = "tests-gateway"))]
pub(crate) fn envelope(payload: &prost_reflect::DynamicMessage, user: i64, character: i64, correlation: Vec<u8>) -> protocol::Request {
    protocol::Request {
        issued: None, correlation_uuid: correlation, external_origin: String::new(),
        application_instance_uuid: vec![9; infinity_core::consts::UUID_LEN],
        authoritative_context: Some(protocol::AuthoritativeContext {
            tenant: String::new(), authenticated_user: Some(protocol::UserIdentifier { sequential: i32::try_from(user).unwrap() }),
            active_character: Some(protocol::Identifier32 { sequential: u32::try_from(character).unwrap() }), identity: None,
        }),
        payload: Some(message::pack(payload)),
    }
}

#[cfg(any(feature = "tests-social", feature = "tests-ships", feature = "tests-content", feature = "tests-space", feature = "tests-lua", feature = "tests-gateway", feature = "tests-economy"))]
pub(crate) type NoticeStream = notices::registry::Registration;

#[cfg(any(feature = "tests-social", feature = "tests-ships", feature = "tests-content", feature = "tests-space", feature = "tests-lua", feature = "tests-gateway", feature = "tests-economy"))]
pub(crate) fn notice_stream(world: &World, application: [u8; 16], character: i64, capacity: usize) -> NoticeStream {
    let hub = world.notice_hub();
    let lease = hub.lease(application);
    let session = world.online_session(character).expect("online character");
    lease.bind(&session, |id| world.online_session(id));
    hub.register(application, capacity)
}

#[cfg(any(feature = "tests-social", feature = "tests-ships", feature = "tests-content", feature = "tests-space", feature = "tests-lua", feature = "tests-gateway", feature = "tests-economy"))]
pub(crate) fn decode_notice(frame: &[u8]) -> (protocol::Notice, prost_reflect::DynamicMessage) {
    use prost::Message;
    let notice = protocol::Notice::decode(&frame[5..]).unwrap();
    let payload = notice.payload.as_ref().unwrap();
    let descriptor = message::message(message::type_name(&payload.type_url)).unwrap();
    let decoded = prost_reflect::DynamicMessage::decode(descriptor, payload.value.as_slice()).unwrap();
    (notice, decoded)
}
