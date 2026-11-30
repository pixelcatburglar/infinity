//! Runtime dispatch for the canonical bulk standing transaction.
use infinity_social::standings::gm::{self, AgentStandingSummary};
use infinity_service::call::CallError;
use infinity_sde::Sde;
use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, space::World};

pub(crate) async fn max_agent_standings(db: &Db, world: &World, sde: &Sde, actor: i64, character: i64) -> Result<AgentStandingSummary, CallError> {
    gm::max_agent_standings(db, sde, actor, character,
        |value, outbox: Outbox| std::future::ready(dispatch_world(value, outbox, world))).await
}
