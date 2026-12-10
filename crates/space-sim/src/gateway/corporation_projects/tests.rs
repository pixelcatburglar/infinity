//! Actual public request consumers shared by corporation-project player flows.
//! Uses the one response/error orchestration, including authored pre-dispatch time.
use prost_reflect::DynamicMessage;
use infinity_wire::protocol;
use crate::gateway::{Gateway, requests, tests::envelope};
pub(crate) async fn send_at(gateway: &Gateway, payload: &DynamicMessage, user: i64, character: i64, application: [u8; 16], at: i64) -> protocol::Response {
    let mut request = envelope(payload, user, character, vec![1; infinity_core::consts::UUID_LEN]);
    request.application_instance_uuid = application.to_vec();
    requests::handle_request_at(gateway, request, None, Some(at)).await
}
#[test]
fn exact_operands_and_private_contribution_fields_roundtrip() {
    use super::{decode, wire, model::*, REQUESTS};
    use crate::gateway::message::{self, child, set};
    use crate::lua::content::corporation_projects::{self as content, model::*};
    use prost_reflect::{ReflectMessage, Value};
    let definitions: content::Definitions = serde_json::from_str(include_str!("../../../lua/content/corporation_projects/policy.json")).unwrap();
    let mut request = message::named("eve_public.goal.api.CreateRequest").unwrap();
    let mut configuration = child(&request.descriptor(), "contribution_configuration").unwrap();
    let manual = child(&configuration.descriptor(), "manual").unwrap();
    set(&mut configuration, "manual", Value::Message(manual)).unwrap();
    set(&mut request, "contribution_configuration", Value::Message(configuration)).unwrap();
    set(&mut request, "desired_progress", Value::U64(u64::MAX)).unwrap();
    set(&mut request, "no_expiry", Value::Bool(false)).unwrap();
    set(&mut request, "default", Value::Bool(false)).unwrap();
    let Request::Create(draft) = decode::decode(REQUESTS[2], &request, &definitions).unwrap() else { panic!("create draft") };
    assert_eq!(draft.desired_progress, u64::MAX);
    assert_eq!(draft.expiry, Some(Expiry::NoExpiry(false)));
    assert_eq!(draft.multiplier, Some(Multiplier::Default(false)));
    let currency = Currency { units: 9_007_199_254_740_993, nanos: 1 };
    assert_eq!(currency.nanounits(), 9_007_199_254_740_993_000_000_001);
    let scalar = ExactScalar::from_wire(0.1).unwrap();
    assert_eq!(scalar.bits, 0.1_f64.to_bits());
    let notice = Notice::Contributed { timestamp: Timestamp { seconds: 1, nanos: 7 }, contributor: 90_000_001, goal: [1; 16], previous_progress: u64::MAX - 1, current_progress: u64::MAX };
    let encoded = wire::notice(&notice).unwrap();
    assert_eq!(encoded.fields().count(), 5);
    assert_eq!(encoded.get_field_by_name("current_progress").unwrap().as_u64(), Some(u64::MAX));
}
