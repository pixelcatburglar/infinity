//! Corporation skyhook browser summaries for `colonyResourcesMgr`.
//! Mirrors `skyhookBrowserController.py`; scoped skyhook state and canonical
//! item types come from the shared queries and `game.items`. This is not a
//! planetary colony service and grants no generic access to reagent custody.
use crate::client::Client;
use infinity_service::{call::{Call, CallResult, db_err}, identity::Identity, items::load_items, values::keyval};
use infinity_storage::dao::items::loading::ItemQuery;
use marshal::Value;

pub(super) async fn list(c: &Client, call: &Call<'_>) -> CallResult {
    if !call.args.is_empty() { return Err(super::rpc::invalid()); }
    let identity = Identity::from_session(&c.session);
    if identity.corp_id <= 0 { return Err(super::rpc::invalid()); }
    let projections = super::queries::list(super::rpc::resources(c), identity, None, Some(identity.corp_id)).await?;
    let ids: Vec<_> = projections.iter().map(|projection| projection.row.item_id).collect();
    let items = load_items(&c.db, &c.sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
    let types: std::collections::HashMap<_, _> = items.iter().map(|item| (item.item_id, item.type_id)).collect();
    let rows = projections.iter().map(|projection| {
        let row = &projection.row;
        let type_id = types.get(&row.item_id).ok_or_else(|| db_err(anyhow::anyhow!("skyhook item missing from corporation projection")))?;
        Ok(keyval([
            ("skyhookID", Value::Int(row.item_id)), ("typeID", Value::Int(i64::from(*type_id))),
            ("solarSystemID", Value::Int(row.system_id)), ("planetID", Value::Int(row.planet_id)),
            ("state", Value::Int(super::components::state(row))),
        ]))
    }).collect::<Result<Vec<_>, infinity_service::call::CallError>>()?;
    Ok(Value::List(rows))
}
