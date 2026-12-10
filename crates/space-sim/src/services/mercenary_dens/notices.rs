//! Post-commit personal den updates and persistent combat notifications.
//! Mirrors mercenary-den notice_listener.py, repository.py and
//! notifications/common/formatters/mercenaryDen.py. Durable records use the
//! existing notification center; registration events never create assets.
use infinity_storage::{Executor, dao::mercenary_dens::Row};
use infinity_service::call::{db_err, CallError};
use infinity_core::messages::mercenary_dens as text;
use infinity_wire::protocol::target_group::Target;
use marshal::Value;
use prost_reflect::DynamicMessage;
use crate::{db::outbox::Outbox, gateway::{mercenary_dens::wire, notices::{GatewayNotice, producer_error}}};
use super::model::Projection;

/// notificationconst.py: structure notification group.
const GROUP_STRUCTURES: i32 = 7;
/// notificationconst.py: MercenaryDenReinforced and MercDenAttacked.
const REINFORCED: i32 = 286;
const ATTACKED: i32 = 287;
/// Client owner identifiers: Deathless Custodians and unknown aggressor.
const OWNER_DEATHLESS_CUSTODIANS: i64 = 1000438;
const OWNER_UNKNOWN: i64 = 3006;
/// Formatter MakeData scales condition fractions to percentages.
const PERCENT: f64 = 100.0;

fn gateway<X>(outbox: &mut Outbox<X>, owner: i64, message: DynamicMessage) -> Result<(), CallError> {
    let target = Target::Character(u32::try_from(owner).map_err(db_err)?);
    outbox.notify_gateway(GatewayNotice::new(target, &message).map_err(producer_error)?);
    Ok(())
}
pub(crate) fn evolution<X>(outbox: &mut Outbox<X>, projection: &Projection) -> Result<(), CallError> {
    gateway(outbox, projection.row.owner_id, wire::evolution_notice(projection).map_err(db_err)?)
}
pub(crate) fn definitions<X>(outbox: &mut Outbox<X>, projection: &Projection) -> Result<(), CallError> {
    gateway(outbox, projection.row.owner_id, wire::definitions_notice(projection).map_err(db_err)?)
}
pub(crate) fn registration<X>(outbox: &mut Outbox<X>, owner: i64, item: i64, type_id: i32) {
    outbox.notify_pilot(owner, "OnMercenaryDenRegistrationSuccess", vec![Value::str(text::REGISTRATION_SUCCESS), Value::dict(vec![
        ("itemID", Value::Int(item)), ("typeID", Value::Int(i64::from(type_id))),
    ])]);
}
pub(crate) fn invalid<X>(outbox: &mut Outbox<X>, owner: i64, type_id: i32, reason: &'static str) {
    outbox.notify_pilot(owner, "OnMercenaryDenRegistrationInvalid", vec![Value::str(reason), Value::dict(vec![
        ("typeID", Value::Int(i64::from(type_id))),
    ])]);
}
pub(crate) fn removed<X>(outbox: &mut Outbox<X>, owner: i64, item: i64) {
    outbox.notify_pilot(owner, "OnMyMercenaryDenRemoved", vec![Value::None, Value::dict([("itemID", Value::Int(item))])]);
}
fn base(sde: &infinity_sde::Sde, row: &Row, aggressor: Option<i64>, corporation_name: &str, alliance_name: &str) -> Result<serde_json::Value, CallError> {
    let planet_type = sde.map.celestial(row.planet_id).and_then(|planet| planet.type_id).ok_or_else(super::authority::refused)?;
    Ok(serde_json::json!({"itemID":row.item_id,"typeID":row.type_id,"solarsystemID":row.system_id,"planetID":row.planet_id,
        "mercenaryDenShowInfoData":["showinfo",row.type_id,row.item_id],"planetShowInfoData":["showinfo",planet_type,row.planet_id],
        "aggressorCharacterID":aggressor.unwrap_or(OWNER_UNKNOWN),"aggressorCorporationName":corporation_name,"aggressorAllianceName":alliance_name}))
}
pub(crate) async fn attacked<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde, row: &Row, shield: f64, armor: f64, hull: f64, aggressor: Option<i64>, corporation_name: &str, alliance_name: &str) -> Result<(), CallError> {
    let mut data = base(sde, row, aggressor, corporation_name, alliance_name)?;
    data["shieldPercentage"] = serde_json::json!(PERCENT * shield);
    data["armorPercentage"] = serde_json::json!(PERCENT * armor);
    data["hullPercentage"] = serde_json::json!(PERCENT * hull);
    infinity_service::notifications::post(ex, outbox, row.owner_id, ATTACKED, GROUP_STRUCTURES, OWNER_DEATHLESS_CUSTODIANS, &data.to_string()).await
}
pub(crate) async fn reinforced<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde, row: &Row, entered: i64, aggressor: Option<i64>, corporation_name: &str, alliance_name: &str) -> Result<(), CallError> {
    let mut data = base(sde, row, aggressor, corporation_name, alliance_name)?;
    let exited = row.reinforced_until.ok_or_else(super::authority::refused)?;
    data["timestampEntered"] = serde_json::json!(entered);
    data["timestampExited"] = serde_json::json!(exited);
    infinity_service::notifications::post(ex, outbox, row.owner_id, REINFORCED, GROUP_STRUCTURES, OWNER_DEATHLESS_CUSTODIANS, &data.to_string()).await
}
