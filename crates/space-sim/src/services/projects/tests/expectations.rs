//! Descriptor-authored independent client contracts for project scenarios.
//! All values originate in scenario inputs. Production response encoders are not
//! used to prepare expectations; exact wallet assertions stay integer-cent based.
use prost_reflect::{DynamicMessage, ReflectMessage, Value as P};
use serde_json::{json, Value};
use crate::gateway::message::{message, child};
use super::capture::{hex, projection};

pub(super) fn named(name: &str) -> DynamicMessage { DynamicMessage::new(message(name).unwrap()) }
pub(super) fn put(message: &mut DynamicMessage, field: &str, value: P) {
    let desc = message.descriptor().get_field_by_name(field).unwrap();
    let empty_list = desc.is_list() && matches!(&value, P::List(items) if items.is_empty());
    if empty_list || (!desc.supports_presence() && !desc.is_list() && !desc.is_map() && value == P::default_value_for_field(&desc)) {
        message.clear_field(&desc);
    } else {
        message.set_field(&desc, value);
    }
}
pub(super) fn nested(message: &mut DynamicMessage, field: &str, build: impl FnOnce(&mut DynamicMessage)) {
    let mut value = child(&message.descriptor(), field).unwrap();
    build(&mut value);
    put(message, field, P::Message(value));
}
pub(super) fn identifier(message: &mut DynamicMessage, field: &str, id: &[u8; 16]) {
    nested(message, field, |value| put(value, "uuid", P::Bytes(id.to_vec().into())));
}
pub(super) fn sequential(message: &mut DynamicMessage, field: &str, id: i64) {
    nested(message, field, |value| {
        let field = value.descriptor().get_field_by_name("sequential").unwrap();
        let id = match field.kind() {
            prost_reflect::Kind::Uint32 => P::U32(id.try_into().unwrap()),
            prost_reflect::Kind::Uint64 => P::U64(id.try_into().unwrap()),
            prost_reflect::Kind::Int32 => P::I32(id.try_into().unwrap()),
            prost_reflect::Kind::Int64 => P::I64(id),
            kind => panic!("unexpected identifier wire kind {kind:?}"),
        };
        value.set_field(&field,id);
    });
}
pub(super) fn timestamp(message: &mut DynamicMessage, field: &str, at: i64) {
    let (seconds, nanos) = infinity_core::time::unix_parts_from_filetime(at);
    nested(message, field, |value| { put(value,"seconds",P::I64(seconds)); put(value,"nanos",P::I32(nanos)); });
}
pub(super) fn organization(message: &mut DynamicMessage, field: &str, corporation: i64) {
    nested(message, field, |value| sequential(value, "corporation", corporation));
}
pub(super) fn goal_request(operation: &str, id: &[u8; 16]) -> DynamicMessage {
    let mut request = named(&format!("eve_public.goal.api.{operation}Request"));
    identifier(&mut request, "goal", id);
    request
}
pub(super) fn corp_request(operation: &str, id: &[u8; 16]) -> DynamicMessage {
    let mut request = named(&format!("eve_public.corporationgoal.api.{operation}Request"));
    identifier(&mut request, if operation == "RedeemMyRewards" { "goal_id" } else { "goal" }, id);
    request
}
pub(super) fn page(request: &mut DynamicMessage, size: u32) {
    nested(request, "page", |value| { put(value,"size",P::U32(size)); put(value,"token",P::String(String::new())); });
}
pub(super) fn manual(name: &str, target: u64, nanos: i32, deadline: Option<i64>) -> DynamicMessage {
    let mut request = named("eve_public.goal.api.CreateRequest");
    put(&mut request, "name", P::String(name.into()));
    put(&mut request, "description", P::String("Project consumer fixture".into()));
    put(&mut request, "desired_progress", P::U64(target));
    put(&mut request, "career", P::EnumNumber(1));
    nested(&mut request,"contribution_configuration", |config| nested(config,"manual", |_| {}));
    match deadline { Some(at) => timestamp(&mut request,"timestamp",at), None => put(&mut request,"no_expiry",P::Bool(true)) }
    put(&mut request,"unlimited",P::Bool(true));
    put(&mut request,"contribution_unlimited",P::Bool(true));
    put(&mut request,"default",P::Bool(true));
    if nanos != 0 {
        let mut pool = child(&request.descriptor(),"reward_pools").unwrap();
        put(&mut pool,"period",P::EnumNumber(1));
        nested(&mut pool,"isk",|isk| nested(isk,"amount",|amount| {
            put(amount,"units",P::I64(0)); put(amount,"nanos",P::I32(nanos));
        }));
        put(&mut request,"reward_pools",P::List(vec![P::Message(pool)]));
    }
    request
}
pub(super) fn attributes(create: &DynamicMessage, creator: i64, corporation: i64,
    at: i64, progress: u64, state: i32, finished: Option<i64>, asset: &[u8;16]) -> DynamicMessage {
    let mut goal = named("eve_public.goal.Attributes");
    timestamp(&mut goal,"created",at);
    sequential(&mut goal,"creator",creator);
    put(&mut goal,"user_input_name",create.get_field_by_name("name").unwrap().into_owned());
    put(&mut goal,"user_input_description",create.get_field_by_name("description").unwrap().into_owned());
    put(&mut goal,"career",P::EnumNumber(1));
    let target = create.get_field_by_name("desired_progress").unwrap().as_u64().unwrap();
    nested(&mut goal,"progress",|value| { put(value,"desired",P::U64(target)); put(value,"current",P::U64(progress)); });
    put(&mut goal,"state",P::EnumNumber(state));
    put(&mut goal,"contribution_config",create.get_field_by_name("contribution_configuration").unwrap().into_owned());
    for field in ["organization","assigner","assignee"] { organization(&mut goal,field,corporation); }
    match finished { Some(at) => timestamp(&mut goal,"finished",at), None => put(&mut goal,"not_finished",P::Bool(true)) }
    if create.has_field_by_name("timestamp") {
        put(&mut goal,"due",create.get_field_by_name("timestamp").unwrap().into_owned());
    } else { put(&mut goal,"no_due_timestamp",P::Bool(true)); }
    for field in ["unlimited","contribution_unlimited","default"] { put(&mut goal,field,P::Bool(true)); }
    let pools = create.get_field_by_name("reward_pools").unwrap();
    if let P::List(pools) = pools.as_ref() {
        let payments = pools.iter().map(|pool| {
            let pool = pool.as_message().unwrap();
            let mut payment = child(&goal.descriptor(),"payment").unwrap();
            identifier(&mut payment,"asset",asset);
            put(&mut payment,"period",P::EnumNumber(1));
            put(&mut payment,"unspecified",P::Bool(true));
            organization(&mut payment,"benefactor",corporation);
            nested(&mut payment,"capacity",|capacity| { put(capacity,"original",P::U64(target)); put(capacity,"remaining",P::U64(target-progress)); });
            let amount = pool.get_field_by_name("isk").unwrap().as_message().unwrap().get_field_by_name("amount").unwrap().into_owned();
            nested(&mut payment,"unit",|unit| put(unit,"amount",amount));
            P::Message(payment)
        }).collect();
        put(&mut goal,"payment",P::List(payments));
    }
    goal
}
pub(super) fn response(request: &DynamicMessage) -> DynamicMessage {
    named(&format!("{}Response",request.descriptor().full_name().strip_suffix("Request").unwrap()))
}
pub(super) fn summary(goal: &[u8;16], actor: i64, progress: u64, redeemed: u64) -> DynamicMessage {
    let mut summary = named("eve_public.goal.ContributorSummary");
    identifier(&mut summary,"goal",goal); sequential(&mut summary,"contributor",actor);
    put(&mut summary,"progress",P::U64(progress));
    let mut earning = child(&summary.descriptor(),"earnings").unwrap();
    nested(&mut earning,"quantity",|quantity| { put(quantity,"total",P::U64(progress)); put(quantity,"redeemed",P::U64(redeemed)); });
    put(&mut summary,"earnings",P::List(vec![P::Message(earning)]));
    summary
}
pub(super) fn reply_value(request: &DynamicMessage, status: u32, status_message: &str, payload: Option<&DynamicMessage>) -> Value {
    json!({"request":projection(request),"status":status,"status_message":status_message,"payload":payload.map(projection)})
}
/// Allocation placeholders never replace quantities, prices, owners or types.
pub(super) fn symbolic(value: &mut Value, symbols: &[([u8;16], &str)]) {
    match value {
        Value::Object(fields) => {
            for key in ["hex","uuid"] {
                if let Some(value) = fields.get_mut(key) {
                    for (id, symbol) in symbols {
                        if *value == hex(id) { *value = json!({"$allocated":symbol}); break; }
                    }
                }
            }
            for value in fields.values_mut() { symbolic(value,symbols); }
        }
        Value::Array(values) => for value in values { symbolic(value,symbols); },
        _ => (),
    }
}
