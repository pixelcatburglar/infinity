//! Jump-clone custody for jumpCloneSvc, mirroring clonejumpsvc.py.
//! Clone bodies and real implant custody live in game.jump_clones and game.items.
//! Ship installation, station-to-ship arrival and carrier cleanup live here too.
//!
//! Lifecycle and transition transaction rules are transport-independent. Their
//! caller holds the market guard through commit and ordered effect dispatch;
//! a caller applying a transition must apply its session before those effects.
//!
//! An accepted installation's unresolved evidence lives only in this process.
//! Shutdown closes acceptance and takes one final pass inside the existing
//! flush budget; an unresolved owner stays until the runtime exits and makes
//! that shutdown fail. Killing the process drops the memory. The database
//! transaction is unchanged and is not replayed from that memory.

/// Carrier cleanup is a real transaction implementation for later ship-loss
/// callers outside this module; it is not re-exported as a second entry point.
pub(crate) mod carrier;
/// Installation acceptance, its service-owned unresolved evidence and the
/// shutdown drain are reached by main through this path.
pub mod invitations;
mod jump_clone_svc;
mod lifecycle;
mod policy;
pub(crate) mod recloner;
mod transition;

use infinity_service::call::{Call, CallResult};
use crate::{client::Client, db::outbox::Outbox, services::{effects::online::OnlineChanged, trade::TradeEffect}};

/// Existing server policy: maximum jump clone name characters.
pub(super) const MAX_CLONE_NAME_LENGTH: usize = 100;

pub(super) enum CloneEffect {
    Trade(Outbox<TradeEffect>),
    Online(OnlineChanged),
}
impl crate::progress::Prepare for CloneEffect {
    fn prepare<'a, 'tx>(&'a mut self, tx: &'a crate::db::Transaction<'tx>, context: &'a mut crate::progress::PrepareCx) -> infinity_storage::transaction::TxFuture<'a, (), crate::progress::PrepareError> {
        match self {
            Self::Trade(outbox) => crate::progress::Prepare::prepare(outbox, tx, context),
            Self::Online(change) => crate::progress::Prepare::prepare(change, tx, context),
        }
    }
}
impl crate::progress::AfterCommit for CloneEffect {
    fn after_commit(&mut self, registry: &crate::progress::Registry, committed: &std::collections::HashSet<String>) -> crate::progress::AfterCommitHandle {
        match self {
            Self::Trade(outbox) => crate::progress::AfterCommit::after_commit(outbox, registry, committed),
            Self::Online(change) => crate::progress::AfterCommit::after_commit(change, registry, committed),
        }
    }
}
impl From<OnlineChanged> for CloneEffect {
    fn from(value: OnlineChanged) -> Self { Self::Online(value) }
}

pub(super) struct Transition {
    pub station: Option<i64>,
    pub system: i64,
    pub constellation: i64,
    pub region: i64,
    pub capsule: i64,
    pub prepared: Option<crate::services::ship::balls::PreparedShip>,
}

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    jump_clone_svc::dispatch(c, call).await
}
