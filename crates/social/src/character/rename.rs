//! Granted character renames and characterRenameMgr chance queries.
//! Mirrors character_rename_svc.py and the charMgr.Rename caller.
//! Uses game.characters and the shared name policy; host session and chat updates
//! consume ProfileUpdate only after the managed transaction succeeds.
use super::{names, runtime::{CharacterRuntime, Context}};
use infinity_core::{consts::{GM_ROLES, TYPE_CHARACTER}, messages::{self, character_profile as text}};
use infinity_service::{call::{db_err, notify_error, user_error, Call, CallError, CallResult}, outbox::Notifications, values::row};
use infinity_storage::{dao::characters::rename as dao, transaction::TransactionContext};
use marshal::Value;

use std::sync::Arc;
/// Committed identity fields used by the live session and chat host adapters.
pub struct ProfileUpdate {
    pub character_id: i64,
    pub name: String,
    pub gender_id: i64,
    pub bloodline_id: i64,
}

/// The eveowners cache row consumed by OnCfgDataChanged and chat presence.
pub fn owner_row(update: &ProfileUpdate) -> Value {
    row(Value::list(["ownerID", "ownerName", "typeID", "gender", "ownerNameID"].map(Value::str)), vec![
        Value::Int(update.character_id), Value::unicode(&update.name),
        Value::Int(i64::from(TYPE_CHARACTER)), Value::Int(update.gender_id), Value::None,
    ])
}

fn selected<C, R: CharacterRuntime>(c: &Context<'_, C, R>) -> Result<i64, CallError> {
    c.session.int("charid").filter(|id| *id > 0).ok_or_else(|| notify_error(text::INVALID_CHARACTER))
}
fn invalid_name() -> CallError { user_error(messages::MSG_CHAR_NAME_INVALID, vec![]) }
fn rename_error(error: infinity_storage::Error) -> CallError {
    if matches!(&error, infinity_storage::Error::Postgres(e) if e.code() == Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION)
        && e.as_db_error().and_then(|e| e.constraint()) == Some("characters_name_idx")) {
        invalid_name()
    } else { db_err(error) }
}

pub async fn rename<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(
    c: &Context<'_, C, R>, name: &str, observers: &[i64],
) -> Result<ProfileUpdate, CallError> {
    let character = selected(c)?;
    if !infinity_config::game().characters.rename_enabled { return Err(notify_error(text::RENAME_DISABLED)); }
    if names::name_shape_code(name) != names::NAME_VALID { return Err(invalid_name()); }
    let name: Arc<str> = Arc::from(name);
    let observers: Arc<[i64]> = Arc::from(observers);
    let user = c.user_id;
    c.db.transaction(|tx, outbox: &mut R::Outbox| {
        let name = Arc::clone(&name);
        let observers = Arc::clone(&observers);
        Box::pin(async move {
        let details = dao::lock_selected(tx, character, user).await.map_err(db_err)?
            .ok_or_else(|| notify_error(text::INVALID_CHARACTER))?;
        if details.chances <= 0 { return Err(notify_error(text::RENAME_UNAVAILABLE)); }
        if infinity_storage::dao::characters::creation::name_taken(tx, &name).await.map_err(db_err)? {
            return Err(invalid_name());
        }
        let changed = dao::rename(tx, character, user, &name).await.map_err(rename_error)?
            .ok_or_else(|| notify_error(text::RENAME_UNAVAILABLE))?;
        let update = ProfileUpdate { character_id: character, name: changed.name,
            gender_id: i64::from(changed.gender_id), bloodline_id: i64::from(changed.bloodline_id) };
        outbox.notify_pilot(character, "OnRenameChanceByGMChanged", vec![Value::Bool(false)]);
        let owner = owner_row(&update);
        for &observer in observers.iter() {
            outbox.notify_pilot(observer, "OnCfgDataChanged", vec![Value::str("eveowners"), owner.clone()]);
        }
        Ok(update)
        })
    }, |update, outbox| std::future::ready(c.runtime.dispatch(update, outbox))).await
}

/// Caller supplies authenticated roles, never a role value from RPC arguments.
pub async fn grant<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(
    c: &Context<'_, C, R>, actor_roles: i64, target: i64,
) -> Result<i64, CallError> {
    if actor_roles & GM_ROLES == 0 { return Err(notify_error(messages::gm::GM_ROLE_REQUIRED)); }
    c.db.transaction(|tx, outbox: &mut R::Outbox| Box::pin(async move {
        let chances = dao::grant(tx, target).await.map_err(db_err)?
            .ok_or_else(|| notify_error(text::INVALID_CHARACTER))?;
        outbox.notify_pilot(target, "OnRenameChanceByGMChanged", vec![Value::Bool(true)]);
        Ok(chances)
    }), |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox))).await
}

/// Rename writes return a committed profile to the host; this route owns queries.
pub async fn dispatch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(
    c: &Context<'_, C, R>, call: &Call<'_>,
) -> Option<CallResult> {
    if (call.service, call.method) != ("characterRenameMgr", "GetDetails") { return None; }
    Some(async {
        let character = selected(c)?;
        let details = dao::details(c.db, character, c.user_id).await.map_err(db_err)?
            .ok_or_else(|| notify_error(text::INVALID_CHARACTER))?;
        Ok(Value::dict([("byGM", Value::Int(details.chances))]))
    }.await)
}
