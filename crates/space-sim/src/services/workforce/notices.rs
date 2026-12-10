//! Workforce notices queued in the same transaction as configuration/state.
//! Mirrors workforce/client/notice_listener.py. Recipients come from the real
//! Hub claim or its committed loss history; no public system broadcast is used.
use std::collections::BTreeSet;
use infinity_storage::{Executor, dao::{alliances, sovereignty::workforce}};
use infinity_service::call::{db_err, CallError};
use infinity_wire::protocol::target_group::Target;
use prost_reflect::DynamicMessage;
use crate::{db::outbox::Outbox, gateway::{workforce::wire, notices::{GatewayNotice, producer_error}}};
use super::model::{Configuration, State};
async fn queue<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, hub: i64, system: i64, message: DynamicMessage) -> Result<(), CallError> {
    let mut recipients = BTreeSet::new();
    for owner in workforce::notice_owners(ex, hub, system).await.map_err(db_err)? {
        let (corporation, alliance) = (owner.corporation, owner.alliance);
        if corporation.is_none() && alliance.is_none() { continue; }
        recipients.extend(alliances::pilots(ex, alliance, if alliance.is_some() { None } else { corporation }).await.map_err(db_err)?);
    }
    for character in recipients {
        outbox.notify_gateway(GatewayNotice::new(Target::Character(u32::try_from(character).map_err(db_err)?), &message).map_err(producer_error)?);
    }
    Ok(())
}
pub(crate) async fn configured<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, hub: i64, system: i64, before: &Configuration, after: &Configuration) -> Result<(), CallError> {
    let message = wire::notice(wire::CONFIGURED, hub, system, wire::configuration(before).map_err(db_err)?, wire::configuration(after).map_err(db_err)?).map_err(db_err)?;
    queue(ex, outbox, hub, system, message).await
}
pub(crate) async fn state_changed<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, hub: i64, system: i64, before: &State, after: &State) -> Result<(), CallError> {
    let message = wire::notice(wire::STATE_CHANGED, hub, system, wire::state(before).map_err(db_err)?, wire::state(after).map_err(db_err)?).map_err(db_err)?;
    queue(ex, outbox, hub, system, message).await
}
