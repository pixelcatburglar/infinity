//! Complete outside-lock mining source preparation for project terminal catch-up.
//! The canonical ledger grouping is shared with natural mining aggregation; each
//! row retains its accepted quantity, event-time organization and source ship.
//! Receipt publication and marker writes stay in the caller's single transaction.
use crate::{dao::mining_ledger::progress::{self, ProgressLog}, db::{Db, outbox::SourceKey}, lua::events::GameEvent, services::mining};
use super::super::Error;

pub(super) struct PreparedMining {
    pub rows: Vec<ProgressLog>,
    pub events: Vec<(SourceKey, GameEvent)>,
}
impl PreparedMining {
    /// This snapshot is deliberately unbounded: taking only one worker page
    /// would permit a terminal refund ahead of already accepted ore deliveries.
    pub(super) async fn prepare(db: &Db, corporation: i64, actors: &[i64]) -> Result<Self, Error> {
        let rows = progress::pending_for_corporation(db, corporation, actors).await?;
        let events = mining::progress::events(&rows)?;
        Ok(Self { rows, events })
    }
}
