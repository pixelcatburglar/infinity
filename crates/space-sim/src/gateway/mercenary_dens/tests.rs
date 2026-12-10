//! Real gateway admission used by the den player-flow capture.
//! Uses the authenticated public request path and the committed database;
//! there is no standalone synthetic encoder probe.
#![cfg(all(feature="tests-content",feature="tests-gateway",feature="tests-combat",feature="tests-ships",feature="tests-services"))]
use prost::Message;
use prost_reflect::DynamicMessage;
use infinity_wire::protocol;

pub(crate) async fn send(gateway: &crate::gateway::Gateway, payload: &DynamicMessage,
    user: i64, character: i64) -> protocol::Response {
    let request = protocol::Request {
        issued: None, correlation_uuid: vec![1; infinity_core::consts::UUID_LEN],
        external_origin: String::new(),
        application_instance_uuid: vec![9; infinity_core::consts::UUID_LEN],
        authoritative_context: Some(protocol::AuthoritativeContext {
            tenant: String::new(),
            authenticated_user: Some(protocol::UserIdentifier { sequential: user.try_into().unwrap() }),
            active_character: Some(protocol::Identifier32 { sequential: character.try_into().unwrap() }),
            identity: None,
        }),
        payload: Some(crate::gateway::message::pack(payload)),
    };
    let response = crate::gateway::requests::handle_request(gateway, request, None).await;
    let encoded = response.encode_to_vec();
    assert_eq!(protocol::Response::decode(encoded.as_slice()).unwrap(), response);
    response
}

pub(crate) fn type_name(url: &str) -> &str {
    crate::gateway::message::type_name(url)
}

pub(crate) fn msg_field(message: &DynamicMessage, field: &str) -> Option<DynamicMessage> {
    crate::gateway::message::msg_field(message, field)
}
