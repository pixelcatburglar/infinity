//! Actual Lua policy pin and live-law departure bridge for alliance maintenance.
//! The canonical billing owner runs ledger catch-up through the existing Db transaction runner.
use crate::{db::{Db, outbox::{Outbox, dispatch_world}}, space::World};
use infinity_service::call::CallError;
use super::policy;

/// Called before the shared automatic-payment scan, including its startup run.
pub(crate) async fn scan_at(db: &Db, world: &World, now: i64) -> Result<(), CallError> {
    let pin = policy::prepare()?;
    let rules = *policy::rules(&pin)?;
    infinity_social::alliances::billing::scan::<_, Outbox, _>(db, &rules, now,
        |value, outbox| dispatch_world(value, outbox, world),
        |alliance| super::alliance_registry::close_overdue(db, world, alliance),
    ).await
}
