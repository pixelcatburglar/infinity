//! Shared corporation and alliance social mechanics. RPC ownership stays with each registry.
//! Mirrors corporation bulletins and address-book organization contacts using game.org_*.
//! Reads require live membership; writes serialize on existing admission owner locks.
//! Label definitions refresh in the editing client or on cache reload, not through invented events.
use infinity_service::{call::{db_err, notify_error, CallError, CallResult}, corporation as permissions, outbox::Notifications};
use infinity_storage::{dao::{alliances, corporations::registry}, Executor, transaction::TransactionContext};
use infinity_core::{consts::ROLE_DIRECTOR, messages};
use marshal::Value;
pub mod bulletins;
pub mod contacts;
pub mod labels;

/// Client appConst.corpRoleChatManager, shared by organization bulletins and mail authority.
pub const ROLE_CHAT_MANAGER: i64 = 36_028_797_018_963_968;
/// Client appConst.corpRoleDiplomat.
const ROLE_DIPLOMAT: i64 = 17_179_869_184;

#[derive(Clone, Copy)]
pub enum Owner { Corporation(i64), Alliance(i64) }
impl Owner {
    pub fn id(self) -> i64 { match self { Self::Corporation(id) | Self::Alliance(id) => id } }
}
#[derive(Clone)]
pub enum Request {
    Bulletins, Contacts, Labels,
    SaveBulletin { title: String, body: String, edit: Option<(i64, i64)> },
    DeleteBulletin(i64), OrderBulletins(Vec<i64>),
    SetContacts(Vec<i64>, f64), EditContacts(Vec<i64>, f64), DeleteContacts(Vec<i64>),
    CreateLabel(String, Option<i32>), EditLabel(i64, Option<String>, Option<i32>), DeleteLabel(i64),
    ChangeLabels(Vec<i64>, i64, bool),
}
fn denied() -> CallError { notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION) }

/// One admission-serialized operation and post-commit outbox for either registry owner.
pub async fn execute<C, O, D>(db: &C, actor: i64, owner: Owner, request: Request, dispatch: D) -> CallResult
where C: TransactionContext<O>, O: Default + Notifications + Send,
    D: FnOnce(Value, O) -> CallResult + Send {
    let corporation = permissions::load(db, actor).await?.filter(|a| a.live).ok_or_else(denied)?.corporation;
    db.transaction(|tx, outbox: &mut O| {
        let request = request.clone();
        Box::pin(async move {
            let alliances = match owner { Owner::Alliance(id) => vec![id], _ => vec![] };
            let mut corps = vec![corporation];
            if let Owner::Corporation(id) = owner { corps.push(id); }
            corps.sort_unstable(); corps.dedup();
            if !registry::lock_admission(tx, &alliances, &corps, &[actor]).await.map_err(db_err)? { return Err(denied()); }
            let authority = permissions::load(tx, actor).await?.filter(|a| a.live && a.corporation == corporation).ok_or_else(denied)?;
            let current_alliance = match owner {
                Owner::Corporation(id) if id == corporation => None,
                Owner::Corporation(_) => return Err(denied()),
                Owner::Alliance(id) => {
                    if !alliances::exists(tx, id).await.map_err(db_err)? { return Err(denied()); }
                    let membership = alliances::corporation_membership(tx, corporation).await.map_err(db_err)?.filter(|m| m.alliance == id).ok_or_else(denied)?;
                    Some(membership)
                }
            };
            let roles = match &request {
                Request::Bulletins => return bulletins::read(tx, owner.id()).await,
                Request::Contacts => return contacts::read(tx, owner.id()).await,
                Request::Labels => return labels::read(tx, owner.id()).await,
                Request::SaveBulletin { .. } | Request::DeleteBulletin(_) | Request::OrderBulletins(_) => ROLE_CHAT_MANAGER,
                _ => ROLE_DIPLOMAT,
            };
            if current_alliance.is_some_and(|m| m.executor != Some(corporation)) || authority.roles[0] & (roles | ROLE_DIRECTOR) == 0 { return Err(denied()); }
            match request {
                Request::SaveBulletin { title, body, edit } => bulletins::save(tx, actor, owner.id(), &title, &body, edit).await,
                Request::DeleteBulletin(id) => bulletins::delete(tx, owner.id(), id).await,
                Request::OrderBulletins(ids) => bulletins::order(tx, actor, owner.id(), &ids).await,
                Request::SetContacts(ids, relationship) => contacts::set(tx, outbox, owner, &ids, relationship).await,
                Request::EditContacts(ids, relationship) => contacts::edit(tx, outbox, owner, &ids, relationship).await,
                Request::DeleteContacts(ids) => contacts::delete(tx, outbox, owner, &ids).await,
                Request::CreateLabel(name, color) => labels::create(tx, owner.id(), &name, color).await,
                Request::EditLabel(id, name, color) => labels::edit(tx, owner.id(), id, name, color).await,
                Request::DeleteLabel(id) => labels::delete(tx, outbox, owner, id).await,
                Request::ChangeLabels(ids, mask, assign) => labels::change(tx, outbox, owner, &ids, mask, assign).await,
                Request::Bulletins | Request::Contacts | Request::Labels => unreachable!(),
            }
        })
    }, |value, outbox| std::future::ready(dispatch(value, outbox))).await
}

pub(super) async fn audience(ex: &(impl Executor + ?Sized), owner: Owner) -> Result<Vec<i64>, CallError> {
    alliances::pilots(ex, match owner { Owner::Alliance(id) => Some(id), _ => None }, match owner { Owner::Corporation(id) => Some(id), _ => None }).await.map_err(db_err)
}
