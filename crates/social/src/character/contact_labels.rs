//! Personal `charMgr` contact labels, mirroring addressbookService.py:990-1155.
//! Definitions reuse the organization label API and `game.org_labels`; masks live
//! in `game.char_contacts`. The authenticated account must own the selected character.
//! The client updates its local label cache; no invented notification is emitted.
use super::*;
use crate::orgs::labels;
use infinity_core::messages;
use infinity_service::call::notify_error;
use infinity_storage::dao::{characters::{contacts as dao, selection}, orgs};

fn invalid() -> CallError { notify_error(messages::contacts::INVALID_LABEL) }
fn id(value: &Value) -> Result<i64, CallError> {
    match value { Value::Int(id) if *id > 0 => Ok(*id), _ => Err(invalid()) }
}
fn color(value: Option<&Value>) -> Result<Option<i32>, CallError> {
    match value {
        None | Some(Value::None) => Ok(None),
        Some(Value::Int(value)) => i32::try_from(*value).map(Some).map_err(|_| invalid()),
        _ => Err(invalid()),
    }
}
#[derive(Clone)]
enum Request {
    Read, Create(String, Option<i32>), Edit(i64, Option<String>, Option<i32>),
    Delete(i64), Change(Vec<i64>, i64, bool),
}
fn parse(call: &Call<'_>) -> Result<Request, CallError> {
    let args = call.args;
    match (call.method, args) {
        ("GetLabels", []) => Ok(Request::Read),
        ("CreateLabel", [name] | [name, _]) => Ok(Request::Create(name.as_text().ok_or_else(invalid)?.into_owned(), color(args.get(1))?)),
        ("EditLabel", [label, name, col]) => {
            let name = if name.is_none() { None } else { Some(name.as_text().ok_or_else(invalid)?.into_owned()) };
            Ok(Request::Edit(id(label)?, name, color(Some(col))?))
        }
        ("DeleteLabel", [label]) => Ok(Request::Delete(id(label)?)),
        ("AssignLabels" | "RemoveLabels", [contacts, mask]) => {
            let mut contacts = contacts.items().ok_or_else(invalid)?.iter().map(id).collect::<Result<Vec<_>, _>>()?;
            contacts.sort_unstable(); contacts.dedup();
            Ok(Request::Change(contacts, id(mask)?, call.method == "AssignLabels"))
        }
        _ => Err(invalid()),
    }
}
pub(super) async fn list<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if !args.is_empty() || !selection::owns(c.db, char_id(c), c.user_id).await.map_err(db_err)? {
        return Err(invalid());
    }
    super::contacts::list(c, args).await
}
pub(super) async fn execute<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> CallResult {
    let request = parse(call)?;
    let owner = char_id(c);
    let user = c.user_id;
    if owner <= 0 { return Err(invalid()); }
    c.db.transaction(|tx, _: &mut R::Outbox| {
        let request = request.clone();
        Box::pin(async move {
            if !dao::lock_label_owner(tx, owner, user).await.map_err(db_err)? { return Err(invalid()); }
            match request {
                Request::Read => labels::read(tx, owner).await,
                Request::Create(name, color) => labels::create(tx, owner, &name, color).await,
                Request::Edit(id, name, color) => labels::edit(tx, owner, id, name, color).await,
                Request::Delete(id) => {
                    if orgs::delete_label(tx, id, owner).await.map_err(db_err)? != 1 { return Err(invalid()); }
                    dao::clear_label(tx, owner, id).await.map_err(db_err)?;
                    Ok(Value::None)
                }
                Request::Change(ids, mask, assign) => {
                    labels::validate_mask(tx, owner, mask).await?;
                    // Noncontacts are deliberately ignored: the client opens its add-contact
                    // dialog after assigning to a single owner not yet in the address book.
                    dao::change_labels(tx, owner, &ids, mask, assign).await.map_err(db_err)?;
                    Ok(Value::None)
                }
            }
        })
    }, |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox))).await
}
