//! Stored appearance and portraits for `paperDollServer`, used by the character creator
//! and `scenePortraitQueue.py`. Reads decode genuine game.characters appearance/portrait blobs.
//! Account-owned writes obey paperdoll permissions; limited updates preserve existing sculpts.
//! Rendering and apparel ownership checks are not implemented here.
use super::*;
use std::sync::Arc;

/// A character's stored paperdoll blob (`appearance` or `portrait`), as the client sent it.
async fn doll_blob<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, id: i64, column: infinity_storage::dao::characters::social::DollColumn) -> Result<Value, CallError> {
    let row = infinity_storage::dao::characters::social::doll_blob(c.db, id, column).await.map_err(db_err)?;
    decode_blob(id, column, row.as_deref())
}

fn decode_blob(id: i64, column: infinity_storage::dao::characters::social::DollColumn, blob: Option<&[u8]>) -> CallResult {
    let Some(blob) = blob else { return Ok(Value::None) };
    let mut value = marshal::loads(blob).map_err(|e| CallError::Internal(anyhow::anyhow!("{} of {id}: {e:?}", column.name())))?;
    if matches!(column, infinity_storage::dao::characters::social::DollColumn::Appearance) {
        zero_doll_nulls(&mut value);
    }
    Ok(value)
}

async fn doll_batch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, args: &[Value]) -> CallResult {
    profile::authenticated(c.user_id)?;
    let ids = profile::request_ids(args)?;
    let rows = infinity_storage::dao::characters::social::appearance_blobs(c.db, &ids).await.map_err(db_err)?;
    let mut blobs: std::collections::HashMap<_, _> = rows.into_iter().map(|row| (row.character_id, row.appearance)).collect();
    Ok(Value::Dict(ids.into_iter().map(|id| {
        let blob = blobs.remove(&id).flatten();
        decode_blob(id, infinity_storage::dao::characters::social::DollColumn::Appearance, blob.as_deref())
            .map(|value| (Value::Int(id), value))
    }).collect::<Result<_, _>>()?))
}

/// The character creator leaves unset sculpt weights and resource variations as None;
/// the client reads them like database columns (`None < 0.0` then `abs(None)` in
/// character.ConvertWeightKeyValue), so serve them as zeros.
fn zero_doll_nulls(v: &mut Value) {
    match v {
        Value::Instance(_, state) => zero_doll_nulls(state),
        Value::Dict(pairs) => pairs.iter_mut().for_each(|(_, v)| zero_doll_nulls(v)),
        Value::List(items) => items.iter_mut().for_each(zero_doll_nulls),
        Value::NewObj { data, .. } => {
            if let Value::Tuple(outer) = data.as_mut() {
                if let Some(Value::Tuple(args)) = outer.first_mut() {
                    let float = matches!(args.first(), Some(Value::Global(c)) if c.ends_with("SculptingRow"));
                    for a in args.iter_mut().skip(1).filter(|a| a.is_none()) {
                        *a = if float { Value::Float(0.0) } else { Value::Int(0) };
                    }
                }
            }
        }
        _ => {}
    }
}

/// The limited editor sends an empty sculpts list, not permission to erase the face.
fn doll_fields(value: &mut Value) -> Option<&mut Vec<(Value, Value)>> {
    match value {
        Value::Dict(fields) => Some(fields),
        Value::Instance(_, state) => doll_fields(state),
        Value::NewObj { dict, .. } => Some(dict),
        _ => None,
    }
}

fn limited_doll(mut incoming: Value, stored: &[u8]) -> Result<Value, CallError> {
    let mut old = marshal::loads(stored).map_err(|error| CallError::Internal(anyhow::anyhow!("stored appearance: {error:?}")))?;
    let old = doll_fields(&mut old).ok_or_else(recustomization::unavailable)?;
    let old_sculpts = old.iter_mut().find(|(key, _)| key.as_text().as_deref() == Some("sculpts"))
        .map(|(_, value)| std::mem::replace(value, Value::None)).ok_or_else(recustomization::unavailable)?;
    let fields = doll_fields(&mut incoming).ok_or_else(recustomization::invalid)?;
    if let Some((_, sculpts)) = fields.iter_mut().find(|(key, _)| key.as_text().as_deref() == Some("sculpts")) {
        *sculpts = old_sculpts;
    } else {
        fields.push((Value::str("sculpts"), old_sculpts));
    }
    Ok(incoming)
}

/// paperDollServer.UpdateExistingCharacter{Full,Limited}(charID, dollInfo, portraitInfo, dollExists)
async fn store_doll<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> CallResult {
    use infinity_storage::dao::characters::recustomization as dao;
    let [id, appearance, portrait, Value::Bool(doll_exists)] = call.args else { return Err(recustomization::invalid()); };
    let id = recustomization::target(c, id)?;
    if appearance.is_none() || portrait.is_none() { return Err(recustomization::invalid()); }
    let full = call.method == "UpdateExistingCharacterFull";
    let portrait = marshal::dumps(portrait);
    let full_blob = full.then(|| marshal::dumps(appearance));
    let inputs = Arc::new((portrait, full_blob, if full { Value::None } else { appearance.clone() }));
    let doll_exists = *doll_exists;
    let user = c.user_id;
    c.db.transaction(|tx, _outbox: &mut R::Outbox| {
        let inputs = Arc::clone(&inputs);
        Box::pin(async move {
            let (portrait, full_blob, appearance) = &*inputs;
            let row = dao::locked(tx, id, user).await.map_err(db_err)?
                .ok_or_else(|| infinity_service::call::user_error(infinity_core::messages::MSG_CHARACTER_NOT_FOUND, vec![]))?;
            let next = if full {
                if !recustomization::full_editor(row.paperdoll_state)
                    || (row.paperdoll_state == recustomization::RESCULPTING && !doll_exists) {
                    return Err(recustomization::unavailable());
                }
                recustomization::NO_RECUSTOMIZATION
            } else { row.paperdoll_state };
            let limited_blob;
            let blob = if let Some(blob) = full_blob { blob.as_slice() } else {
                let stored = row.appearance.as_deref().ok_or_else(recustomization::unavailable)?;
                limited_blob = marshal::dumps(&limited_doll(appearance.clone(), stored)?);
                limited_blob.as_slice()
            };
            if !dao::store_doll(tx, id, user, row.paperdoll_state, next, blob, portrait).await.map_err(db_err)? {
                return Err(recustomization::unavailable());
            }
            Ok(Value::None)
        })
    }, |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox))).await
}

pub(super) async fn dispatch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    let me = char_id(c);
    Some(match (call.service, call.method) {
        ("paperDollServer", "GetMyPaperDollData") | ("paperDollServer", "GetPaperDollData") => {
            let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(me);
            doll_blob(c, id, infinity_storage::dao::characters::social::DollColumn::Appearance).await
        }
        ("paperDollServer", "GetPaperDollDataBatch") => doll_batch(c, call.args).await,
        // (portraits, portraitData): ccSvc reads portraits[0].
        ("paperDollServer", "GetPaperDollPortraitDataFor") => {
            let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(me);
            doll_blob(c, id, infinity_storage::dao::characters::social::DollColumn::Portrait).await.map(|p| {
                let portraits = if p.is_none() { vec![] } else { vec![p] };
                Value::tuple([Value::List(portraits), Value::None])
            })
        }
        ("paperDollServer", "UpdateExistingCharacterFull") | ("paperDollServer", "UpdateExistingCharacterLimited") => {
            store_doll(c, call).await
        }
        _ => return None,
    })
}
