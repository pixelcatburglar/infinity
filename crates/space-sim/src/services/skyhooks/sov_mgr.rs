//! `sovMgr` skyhook cleanup adapters for `sovSvc.py`.
//! Shared ownership transactions use game.skyhooks and corporation wallets;
//! acquisition and destruction remain independent operations. Hub queries and
//! other sovereignty operations belong to their existing service handlers.
use crate::client::Client;
use infinity_service::{call::{Call, CallResult}, identity::Identity};
use marshal::Value;
use super::rpc::{ids, invalid, optional_id, resources};

pub(super) async fn run(c: &Client, call: &Call<'_>, identity: Identity) -> CallResult {
    let processed = match (call.method, call.args) {
        ("AcquireSkyhooks", [items, acl]) => super::ownership::acquire(resources(c), identity, ids(items)?, optional_id(acl)?).await?,
        ("DestroySkyhooks", [items]) => super::ownership::destroy(resources(c), identity, ids(items)?).await?,
        _ => return Err(invalid()),
    };
    Ok(Value::List(processed.into_iter().map(Value::Int).collect()))
}
