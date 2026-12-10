//! Account-owned appearance permissions for charUnboundMgr and charMgr.
//! Mirrors paperdoll/common/state.py, ccSvc.py and characterCreationContainer.py.
//! Uses game.characters and character_respec plus startup SDE bloodlines. Rendering,
//! apparel ownership and the client's missing-genderID call-site defect are not repaired here.
use super::*;
use infinity_core::{consts::{dogma::CHAR_ATTRIBUTES, GM_ROLES}, messages};
use infinity_service::{call::{notify_error, user_error}, outbox::Notifications};
use infinity_storage::dao::characters::{attributes, recustomization as dao};
use super::rename::ProfileUpdate;
use std::sync::Arc;

/// paperdoll/common/state.py: State.no_recustomization.
pub const NO_RECUSTOMIZATION: i32 = 0;
/// paperdoll/common/state.py: State.resculpting.
pub const RESCULPTING: i32 = 1;
/// paperdoll/common/state.py: State.no_existing_customization.
pub const NO_EXISTING_CUSTOMIZATION: i32 = 2;
/// paperdoll/common/state.py: State.full_recustomizing (legacy bloodline-only editor).
pub const FULL_RECUSTOMIZING: i32 = 3;
/// paperdoll/common/state.py: State.force_recustomize.
pub const FORCE_RECUSTOMIZE: i32 = 4;

pub(super) fn invalid() -> CallError { notify_error(messages::character_profile::RECUSTOMIZATION_INVALID) }
pub(super) fn unavailable() -> CallError { notify_error(messages::character_profile::RECUSTOMIZATION_UNAVAILABLE) }
fn missing() -> CallError { user_error(messages::MSG_CHARACTER_NOT_FOUND, vec![]) }

/// Before selection, ownership is checked in SQL; in game only the selected pilot may edit.
pub(super) fn target<C, R: CharacterRuntime>(c: &Context<'_, C, R>, value: &Value) -> Result<i64, CallError> {
    profile::authenticated(c.user_id)?;
    let id = value.as_int().filter(|id| *id > 0).ok_or_else(invalid)?;
    let selected = char_id(c);
    if selected > 0 && selected != id { return Err(missing()); }
    Ok(id)
}

pub(super) fn full_editor(state: i32) -> bool {
    matches!(state, RESCULPTING | NO_EXISTING_CUSTOMIZATION | FORCE_RECUSTOMIZE)
}

/// Return committed identity to the host; the host changes its session/Hub after this returns.
pub async fn update<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>, observers: &[i64]) -> Result<ProfileUpdate, CallError> {
    let [character, value] = call.args else { return Err(invalid()); };
    let character = target(c, character)?;
    let value = value.as_int().and_then(|value| i32::try_from(value).ok()).ok_or_else(invalid)?;
    let gender = match call.method {
        "UpdateCharacterGender" if matches!(value, 0 | 1) => true,
        "UpdateCharacterBloodline" => false,
        _ => return Err(invalid()),
    };
    let bloodline_race = if gender { None } else { Some(c.sde.characters.bloodline(i64::from(value)).ok_or_else(invalid)?.race_id) };
    let sde = Arc::clone(c.sde);
    let observers: Arc<[i64]> = Arc::from(observers);
    let user = c.user_id;
    c.db.transaction(|tx, outbox: &mut R::Outbox| {
        let sde = Arc::clone(&sde);
        let observers = Arc::clone(&observers);
        Box::pin(async move {
        let row = dao::locked(tx, character, user).await.map_err(db_err)?.ok_or_else(missing)?;
        let mut update = ProfileUpdate { character_id: character, name: row.name, gender_id: i64::from(row.gender_id), bloodline_id: i64::from(row.bloodline_id) };
        if gender {
            if !full_editor(row.paperdoll_state) { return Err(unavailable()); }
            if !dao::gender(tx, character, user, row.paperdoll_state, value).await.map_err(db_err)? { return Err(unavailable()); }
            update.gender_id = i64::from(value);
        } else {
            let race = bloodline_race.ok_or_else(invalid)?;
            if race != Some(i64::from(row.race_id)) { return Err(invalid()); }
            // Full sculpt editors send the unchanged bloodline before saving the doll.
            if row.paperdoll_state != FULL_RECUSTOMIZING && !(full_editor(row.paperdoll_state) && value == row.bloodline_id) { return Err(unavailable()); }
            let state = attributes::initialize_respec(tx, character, infinity_config::game().characters.free_respecs).await.map_err(db_err)?;
            if state.bases.is_none() {
                let effective = crate::skills::attributes::base_character_attributes_from(&sde, character, None, Some(row.bloodline_id))?;
                let bases = CHAR_ATTRIBUTES.map(|id| effective[&id] as i32);
                if !attributes::save_bases(tx, character, &bases, &state).await.map_err(db_err)? { return Err(unavailable()); }
            }
            let next = if row.paperdoll_state == FULL_RECUSTOMIZING { NO_RECUSTOMIZATION } else { row.paperdoll_state };
            if !dao::bloodline(tx, character, user, row.paperdoll_state, value, next).await.map_err(db_err)? { return Err(unavailable()); }
            update.bloodline_id = i64::from(value);
        }
        for observer in observers.iter() {
            outbox.notify_pilot(*observer, "OnCfgDataChanged", vec![Value::str("eveowners"), super::rename::owner_row(&update)]);
        }
        Ok(update)
        })
    }, |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox))).await
}

/// Explicit GM entry point; the host supplies authenticated account roles, not target roles.
pub async fn grant<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, character: i64, state: i32, actor_roles: i64) -> CallResult {
    profile::authenticated(c.user_id)?;
    if actor_roles & GM_ROLES == 0 { return Err(user_error(messages::MSG_CRP_ACCESS_DENIED, vec![])); }
    if character <= 0 || !matches!(state, RESCULPTING | FULL_RECUSTOMIZING) { return Err(invalid()); }
    c.db.transaction(|tx, outbox: &mut R::Outbox| Box::pin(async move {
        if !dao::grant(tx, character, state).await.map_err(db_err)? { return Err(missing()); }
        outbox.notify_pilot(character, "OnCharacterHandler", vec![]);
        Ok(Value::None)
    }), |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox))).await
}

pub async fn dispatch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("charMgr", "GetPaperdollState") { return None; }
    Some(async {
        let character = match call.args {
            [] => target(c, &Value::Int(char_id(c)))?,
            [value] => target(c, value)?,
            _ => return Err(invalid()),
        };
        let state = dao::state(c.db, character, c.user_id).await.map_err(db_err)?.ok_or_else(missing)?;
        Ok(Value::Int(i64::from(state)))
    }.await)
}
