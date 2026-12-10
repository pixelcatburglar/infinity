//! crateService RPCs used by eve/client/script/ui/crate/controller.py and
//! recruitment_crate_controller.py. The SDE catalogue supplies preview data;
//! instance previews consult authenticated inventory. Destination queries and
//! opening support direct lists, docked native choices and validated authored special rewards.

use super::catalogue;
use crate::client::Client;
use infinity_service::call::{value_positive_id, Call, CallResult};
use infinity_service::identity::Identity;
use marshal::Value;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let identity = Identity::from_session(&c.session);
    let id = || value_positive_id(call.args.first());
    Some(match call.method {
        "GetCrate" => match id().and_then(|id| i32::try_from(id).ok()) {
            Some(_) => Ok(Value::list([])),
            None => Err(super::invalid_source()),
        },
        "PeekInsideCrate" => match id().and_then(|id| i32::try_from(id).ok()) {
            Some(type_id) => catalogue::directory(c, type_id, false, &identity).await,
            None => Err(super::invalid_source()),
        },
        "CustomGetLootFromFixedCrate" | "PeekInsideFixedCrate" => match id() {
            Some(item_id) => catalogue::instance(c, item_id, call.method == "CustomGetLootFromFixedCrate").await,
            None => Err(super::invalid_source()),
        },
        "GetCrateLocation" => match id() {
            Some(source) => super::opening::location(c, source).await,
            None => Err(super::invalid_source()),
        },
        "OpenCrate" => match (id(), call.request) {
            (Some(source), Some(request)) => super::opening::open(c, source, 1, false, None, Some(request)).await,
            _ => Err(super::invalid_source()),
        },
        "ClaimLootFromCrateStack" => match (id(), call.args.get(1), call.request) {
            (Some(source), Some(Value::Int(amount)), Some(request)) => match i32::try_from(*amount) {
                Ok(amount) => super::opening::open(c, source, amount, true, None, Some(request)).await,
                Err(_) => Err(super::invalid_source()),
            },
            _ => Err(super::invalid_source()),
        },
        "CustomOpenCrate" => match (call.args.len(), id(), value_positive_id(call.args.get(1)).and_then(|id| i32::try_from(id).ok()), call.request) {
            (2, Some(source), Some(selected), Some(request)) => super::opening::open(c, source, 1, false, Some(selected), Some(request)).await,
            _ => Err(super::invalid_source()),
        },
        "ClaimLoot" => match infinity_economy::crates::claims::arguments(call) {
            Some((item, destination, flag)) => infinity_economy::crates::claims::claim_loot(&c.db, identity.char_id, item, destination, flag).await,
            None => Err(super::invalid_source()),
        },
        "ClaimSkillBundle" | "ClaimFitting" => super::special::claim(c, call, call.method == "ClaimFitting").await,
        _ => return None,
    })
}
