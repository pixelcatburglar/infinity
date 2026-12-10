//! Authenticated skyhook and reagent-silo space-component calls.
//! Mirrors `spacecomponents/client/components/{orbitalSkyhook,linkWithShip}.py`.
//! Durable authority is shared with the skyhook services; extraction never exposes
//! either bay as an ordinary transferable inventory. Unknown methods are refused.
use crate::client::Client;
use infinity_service::{call::{CallResult, db_err}, identity::Identity};
use infinity_storage::dao::skyhooks;
use marshal::Value;
use super::{authority, model::Resources};

/// `orbitalSkyhook/const.py` operating-state identifiers, not policy values.
pub(crate) fn state(row: &skyhooks::SkyhookRow) -> i64 {
    match row.state.as_str() {
        "shield_vulnerable" => 210,
        "armor_reinforce" => 211,
        "armor_vulnerable" => 212,
        "hull_reinforce" => 213,
        "hull_vulnerable" => 214,
        _ => 0,
    }
}

pub(crate) async fn call(c: &mut Client, item: i64, component: &str, method: &str, args: &[Value]) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let resources = Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() };
    match (component, method, args) {
        ("orbitalSkyhook", "IsCharacterAuthorised", []) => {
            let row = skyhooks::read(&c.db, item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            Ok(Value::Bool(authority::authorised(&c.db, identity.char_id, &row).await?))
        }
        ("orbitalSkyhook", "ExtractReagentsToShip", [Value::Int(flag), Value::Int(quantity)]) => {
            let flag = i32::try_from(*flag).map_err(|_| authority::refused())?;
            super::storage::extract(resources, identity, item, flag, *quantity).await.map(Value::Int)
        }
        ("linkWithShip", "InitiateLink", []) | ("linkWithShip", "InitiateLinkQuick", []) => {
            super::theft::initiate(resources, identity, item, method == "InitiateLinkQuick").await?;
            Ok(Value::None)
        }
        _ => Err(authority::refused()),
    }
}
