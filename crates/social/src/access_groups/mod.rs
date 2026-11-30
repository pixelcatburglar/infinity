//! Access groups for `eve/client/script/ui/structure/accessGroups/` and shared bookmarks.
//! Membership is stored in game access-group tables and resolved against live affiliations.
//! Structure ACL policies and immediate affiliation-change cache eviction are unsupported.
pub mod authority;
mod owner_group_manager;

use std::sync::OnceLock;
use tokio::sync::{Mutex, MutexGuard};
use infinity_service::{call::{Call, CallResult}, outbox::Notifications};
use infinity_storage::transaction::TransactionContext;
use infinity_core::session::Session;
use infinity_sde::Sde;
use marshal::Value;
use std::sync::Arc;

/// `ownergroups/ownergroupConst.py`: no matching membership.
pub(crate) const NONE: i32 = -1;
/// `ownergroups/ownergroupConst.py`: member.
pub const MEMBER: i32 = 0;
/// `ownergroups/ownergroupConst.py`: manager.
pub(crate) const MANAGER: i32 = 1;
/// `ownergroups/ownergroupConst.py`: administrator.
pub const ADMIN: i32 = 2;
/// `ownergroups/ownergroupConst.py`: excluded.
pub(crate) const EXCLUDED: i32 = 3;
/// `ownergroups/ownergroupConst.py`: public owner ID.
pub(crate) const PUBLIC: i64 = 0;

/// Serializes commits and notifications so revocation cannot be overtaken by an older
/// update. Shared reads also hold this gate so an old read cannot refill an evicted cache.
pub async fn lock() -> MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(())).lock().await
}

pub async fn dispatch<C, O, D, P>(db: &C, session: &Session, sde: &Arc<Sde>, online: P, call: &Call<'_>, dispatch: D) -> Option<CallResult>
where C: TransactionContext<O>, O: Default + Notifications, D: Fn(Value, O) -> CallResult + Sync, P: FnOnce() -> Vec<i64> + Send {
    if call.service != "ownerGroupManager" { return None; }
    let context = Context { db, session, sde };
    owner_group_manager::dispatch(&context, call, online, &dispatch).await
}

struct Context<'a, C> {
    db: &'a C,
    session: &'a Session,
    sde: &'a Arc<Sde>,
}

