//! Owner-only, post-commit tactical-operation notices.
//! Mirrors `mercenaryden/client/notice_listener.py`. Payloads come from frozen
//! durable activity projections or actual terminal settlement deltas; the typed
//! transaction outbox delivers them only after commit. Client-local notification
//! center events and UI signals are not emitted by the server.
use infinity_service::call::{db_err, CallError};
use infinity_wire::protocol::target_group::Target;
use prost_reflect::DynamicMessage;
use crate::{db::outbox::Outbox, gateway::{mercenary_dens::activity_wire as wire, notices::{GatewayNotice, producer_error}}};
use super::{Activity, Uuid};

fn queue<X>(outbox: &mut Outbox<X>, owner: i64, payload: DynamicMessage) -> Result<(), CallError> {
    let target = Target::Character(u32::try_from(owner).map_err(db_err)?);
    outbox.notify_gateway(GatewayNotice::new(target, &payload).map_err(producer_error)?);
    Ok(())
}
pub(crate) fn added<X>(outbox: &mut Outbox<X>, activity: &Activity) -> Result<(), CallError> {
    queue(outbox, activity.owner_id, wire::added(activity).map_err(db_err)?)
}
pub(crate) fn started<X>(outbox: &mut Outbox<X>, activity: &Activity) -> Result<(), CallError> {
    queue(outbox, activity.owner_id, wire::started(activity).map_err(db_err)?)
}
/// Impacts are the amounts actually applied, including clamping at den limits.
pub(crate) fn completed<X>(outbox: &mut Outbox<X>, owner: i64, den: i64, id: Uuid, development_impact: i64, anarchy_impact: i64, infomorph_bonus: i64) -> Result<(), CallError> {
    queue(outbox, owner, wire::completed(den, &id, development_impact, anarchy_impact, infomorph_bonus).map_err(db_err)?)
}
pub(crate) fn removed<X>(outbox: &mut Outbox<X>, owner: i64, den: i64, id: Uuid) -> Result<(), CallError> {
    queue(outbox, owner, wire::removed(den, &id).map_err(db_err)?)
}
