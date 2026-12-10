//! Private `charMgr` notebook handlers, mirroring
//! `eve/client/script/ui/shared/neocom/notepad.py`.
//! Uses `game.owner_notes` through storage; selected session character owns every note.
//! Settings retain repeated labels and ordered chunks; no folder tree is interpreted here.
use super::*;
use infinity_core::messages::character_profile as messages;
use infinity_service::call::notify_error;
use infinity_storage::dao::characters::owner_notes as dao;
use std::borrow::Cow;

/// notepad.py: NamePopup(maxLength=80) for note titles, excluding the `N:` prefix.
const MAX_TITLE: usize = 80;
/// notepad.py: SetSetting slices serialized settings into 6000-character chunks.
const MAX_SETTING_CHUNK: usize = 6000;

fn invalid() -> CallError { notify_error(messages::INVALID_NOTE) }
fn selected<C, R: CharacterRuntime>(c: &Context<'_, C, R>) -> Result<(i64, i64), CallError> {
    let owner = char_id(c);
    let user = c.user_id;
    if owner <= 0 || user <= 0 { return Err(notify_error(messages::CHARACTER_NOT_OWNED)); }
    Ok((owner, user))
}
fn id(args: &[Value]) -> Result<i64, CallError> {
    args.first().and_then(Value::as_int).filter(|id| *id > 0).ok_or_else(invalid)
}
fn text(value: &Value) -> Result<Cow<'_, str>, CallError> { value.as_text().ok_or_else(invalid) }
fn validate(label: &str, note: Option<&str>) -> Result<(), CallError> {
    let Some((kind, title)) = label.split_once(':') else { return Err(invalid()) };
    if title.is_empty() || !matches!(kind, "N" | "I" | "S") { return Err(invalid()); }
    if kind == "N" && title.encode_utf16().count() > MAX_TITLE { return Err(invalid()); }
    if kind == "S" && note.is_some_and(|text| text.encode_utf16().count() > MAX_SETTING_CHUNK) { return Err(invalid()); }
    Ok(())
}

pub(super) async fn labels<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if !args.is_empty() { return Err(invalid()); }
    let (owner, _) = selected(c)?;
    Ok(Value::list(dao::list(c.db, owner).await.map_err(db_err)?.into_iter().map(|row| keyval([
        ("noteID", Value::Int(row.note_id)), ("label", Value::unicode(row.label)),
    ]))))
}
pub(super) async fn get<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if args.len() != 1 { return Err(invalid()); }
    let (owner, _) = selected(c)?;
    let row = dao::get(c.db, owner, id(args)?).await.map_err(db_err)?
        .ok_or_else(|| notify_error(messages::NOTE_NOT_FOUND))?;
    Ok(Value::list([keyval([
        ("noteID", Value::Int(row.note_id)), ("label", Value::unicode(row.label)), ("note", Value::unicode(row.note)),
    ])]))
}
pub(super) async fn add<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if args.len() != 2 { return Err(invalid()); }
    let (owner, user) = selected(c)?;
    let label = text(&args[0])?;
    let note = text(&args[1])?;
    validate(&label, Some(&note))?;
    let note_id = dao::add(c.db, owner, user, &label, &note).await.map_err(db_err)?
        .ok_or_else(|| notify_error(messages::CHARACTER_NOT_OWNED))?;
    Ok(Value::Int(note_id))
}
pub(super) async fn edit<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if !matches!(args.len(), 2 | 3) { return Err(invalid()); }
    let (owner, user) = selected(c)?;
    let note_id = id(args)?;
    let label = text(&args[1])?;
    let note = args.get(2).map(text).transpose()?;
    validate(&label, note.as_deref())?;
    if !dao::edit(c.db, owner, user, note_id, &label, note.as_deref()).await.map_err(db_err)? {
        return Err(notify_error(messages::NOTE_NOT_FOUND));
    }
    Ok(Value::None)
}
pub(super) async fn remove<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    if args.len() != 1 { return Err(invalid()); }
    let (owner, user) = selected(c)?;
    if !dao::remove(c.db, owner, user, id(args)?).await.map_err(db_err)? {
        return Err(notify_error(messages::CHARACTER_NOT_OWNED));
    }
    Ok(Value::None)
}
