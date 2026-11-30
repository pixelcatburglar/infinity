//! Durable NPC target-ignore ownership and writes behind the host's GM command.
//! Uses game.characters; live actor publication and its acknowledgements remain
//! in the host, under the existing economy guard and after transaction commit.
use infinity_service::{call::{db_err, user_error, CallError}, identity::Identity};
use infinity_storage::{Executor, dao::characters::{npc_control as dao, selection}};
fn no_character() -> CallError {
    user_error(infinity_core::messages::MSG_SLASH_ERROR, vec![("reason".into(), marshal::Value::unicode(infinity_core::messages::gm::GM_ARGS_NO_CHARACTER))])
}
pub fn selected(identity: &Identity) -> Result<i64, CallError> {
    if identity.char_id <= 0 { return Err(no_character()); }
    Ok(identity.char_id)
}
pub async fn status(ex: &(impl Executor + ?Sized), identity: &Identity, user: i64) -> Result<bool, CallError> {
    let character = identity.char_id;
    if character <= 0 || !selection::owns(ex, character, user).await.map_err(db_err)? { return Err(no_character()); }
    dao::get(ex, character).await.map_err(db_err)?.ok_or_else(no_character)
}
pub async fn set(ex: &(impl Executor + ?Sized), character: i64, user: i64, desired: Option<bool>) -> Result<bool, CallError> {
    if character <= 0 { return Err(no_character()); }
    dao::set(ex, character, user, desired).await.map_err(db_err)?.ok_or_else(no_character)
}
