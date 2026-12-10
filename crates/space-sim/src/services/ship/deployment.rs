//! Native ship.Drop adapter for personal dens, mobile deployables, Hubs and boxes.
//! `eveMisc.LaunchFromShip` consumes per-source IDs or user errors. Ordinary
//! non-secure boxes use the same launch core as Jettison; protected boxes do
//! not fall back to ordinary cargo.
use marshal::Value;
use crate::client::Client;
use infinity_core::consts::GROUP_SOLAR_SYSTEM;
use crate::services::{item_launch, sovereignty::{Resources, deploy::{self, DeployRequest}}}; use infinity_service::call::{Call, CallResult, notify_error}; use infinity_service::identity::Identity;

pub(super) async fn drop_items(c: &mut Client, call: &Call<'_>) -> CallResult {
    let invalid = || notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID);
    if !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(v) if v.is_empty()) { return Err(invalid()); }
    let (requests, behalf) = item_launch::parse(call.args).map_err(|()| invalid())?;
    let system = c.session.int("solarsystemid").ok_or_else(invalid)?;
    if !call.bound || c.session.int("stationid").is_some() || !matches!(call.bind_params, Some(Value::Tuple(v)) if matches!(v.as_slice(), [Value::Int(id), Value::Int(group)] if *id == system && *group == GROUP_SOLAR_SYSTEM)) { return Err(invalid()); }
    let identity = Identity::from_session(&c.session);
    c.world.abort_safe_logoff(identity.char_id, crate::space::safe_logoff::Reason::Launch);
    let resources = Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() };
    let mut result = Vec::with_capacity(requests.len());
    for (id, quantity) in requests {
        let source = infinity_service::items::load_items(&c.db, &c.sde, infinity_storage::dao::items::loading::ItemQuery::Id(id)).await.map_err(infinity_service::call::db_err)?.into_iter().next();
        let mobile = source.as_ref().is_some_and(|item| super::deployables::placement::supported(&c.sde, item.type_id));
        let value = if source.as_ref().is_some_and(|item| c.sde.types.get(item.type_id).and_then(|ty|ty.group_id)==Some(infinity_core::consts::mercenary_dens::GROUP_MERCENARY_DEN)) {
            let resources = crate::services::mercenary_dens::model::Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() };
            match crate::services::mercenary_dens::deployment::deploy(resources, identity.clone(), id, quantity, behalf).await {
                Ok(item) => Value::list([Value::Int(item)]),
                Err(error) => item_launch::error_value(error)?,
            }
        } else if source.as_ref().is_some_and(|item| c.sde.space_components.skyhook(item.type_id).is_some()) {
            let resources = crate::services::skyhooks::model::Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() };
            match crate::services::skyhooks::deployment::deploy(resources, identity.clone(), id, quantity, behalf).await {
                Ok(item) => Value::list([Value::Int(item)]),
                Err(error) => item_launch::error_value(error)?,
            }
        } else if source.as_ref().is_some_and(|item| super::space_items::physical_type(&c.sde, item.type_id)) {
            match super::space_items::launch::drop_box(c, call, id, quantity, behalf).await {
                Ok(ids) => Value::list(ids.into_iter().map(Value::Int)),
                Err(error) => item_launch::error_value(error)?,
            }
        } else if mobile {
            let dropped = match i32::try_from(quantity) {
                Ok(quantity) => super::deployables::placement::drop_one(&c.db, &c.world, &c.sde, &identity, id, quantity, behalf).await,
                Err(_) => Err(notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION)),
            };
            match dropped {
                Ok(dropped) => Value::list([Value::Int(dropped.item_id)]),
                Err(error) => item_launch::error_value(error)?,
            }
        } else {
            let deployed = match i32::try_from(quantity) {
                Ok(quantity) => deploy::deploy(resources.clone(), identity.clone(), DeployRequest { source_item_id: id, quantity, whose_behalf: behalf }).await,
                Err(_) => Err(invalid()),
            };
            match deployed {
                Ok(deployed) => Value::list([Value::Int(deployed.item_id)]),
                Err(error) => item_launch::error_value(error)?,
            }
        };
        result.push((Value::Int(id), value));
    }
    Ok(Value::Dict(result))
}
