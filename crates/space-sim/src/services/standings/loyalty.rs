//! Real-world dispatch adapter for GM loyalty changes; all authority and mutations live in social.
use infinity_social::standings::loyalty::{self, Balance, Change, Scope};
use infinity_service::{call::CallError, identity::Identity};
use infinity_sde::Sde;
use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, space::World};

pub(crate) async fn gm_change(db: &Db, world: &World, sde: &std::sync::Arc<Sde>, identity: Identity, issuer: i64, scope: Scope, change: Change) -> Result<Balance, CallError> {
    loyalty::gm_change(db, sde, identity, issuer, scope, change,
        |value, outbox: Outbox| std::future::ready(dispatch_world(value, outbox, world))).await
}

#[cfg(all(test, feature = "tests-social"))]
mod tests;
