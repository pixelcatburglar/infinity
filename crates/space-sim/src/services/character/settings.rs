//! Persistent opaque charMgr settings, mirroring characterSettingsSvc.py Save/Get/Delete.
//! Uses `game.character_settings`; blobs round-trip in their original Python string
//! flavour. Fleet setup YAML is validated by the fleet owner, not a second parser.
use super::*;
use infinity_core::messages;
use infinity_service::call::{notify_error, CallError};
use infinity_storage::dao::characters::settings;

/// characterSettingsSvc.Save rejects values longer than this client limit.
const MAX_SETTING_LENGTH: usize = 102400;

fn setting_key(value: &Value) -> Option<&str> {
    let key = match value {
        Value::Bytes(v) => std::str::from_utf8(v).ok()?,
        Value::SharedBytes(v) => std::str::from_utf8(v).ok()?,
        Value::Unicode(v) => v.as_str(),
        _ => return None,
    };
    (!key.is_empty() && !key.contains('\0')).then_some(key)
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "charMgr" || !matches!(call.method, "GetCharacterSettings" | "SaveCharacterSetting" | "DeleteCharacterSetting") { return None; }
    Some(handle(c, call).await)
}

async fn handle(c: &Client, call: &Call<'_>) -> CallResult {
    let invalid = || notify_error(messages::character_settings::INVALID_INPUT);
    let me = char_id(c);
    if me <= 0 { return Err(invalid()); }
    match (call.method, call.args) {
        ("GetCharacterSettings", []) => {
            let rows = settings::list(&c.db, me).await.map_err(|e| CallError::Internal(e.into()))?;
            let entries = rows.into_iter().map(|row| {
                let value = if row.is_unicode {
                    Value::Unicode(String::from_utf8(row.value).map_err(|e| CallError::Internal(e.into()))?)
                } else { Value::Bytes(row.value) };
                Ok((Value::str(row.key), value))
            }).collect::<Result<Vec<_>, CallError>>()?;
            Ok(Value::Dict(entries))
        }
        ("SaveCharacterSetting", [key, value]) => {
            let key = setting_key(key).ok_or_else(invalid)?;
            let (bytes, unicode, length) = match value {
                Value::Bytes(v) => (v.as_slice(), false, v.len()),
                Value::SharedBytes(v) => (v.as_ref(), false, v.len()),
                Value::Unicode(v) => (v.as_bytes(), true, v.encode_utf16().count()),
                Value::None => {
                    settings::delete(&c.db, me, &key).await.map_err(|e| CallError::Internal(e.into()))?;
                    return Ok(Value::None);
                }
                _ => return Err(invalid()),
            };
            if length > MAX_SETTING_LENGTH { return Err(invalid()); }
            if bytes.is_empty() {
                settings::delete(&c.db, me, &key).await.map_err(|e| CallError::Internal(e.into()))?;
            } else {
                if key == "fleetSetups" && !crate::services::fleets::setup::valid_saved(bytes) { return Err(invalid()); }
                settings::set(&c.db, me, &key, bytes, unicode).await.map_err(|e| CallError::Internal(e.into()))?;
            }
            Ok(Value::None)
        }
        ("DeleteCharacterSetting", [key]) => {
            let key = setting_key(key).ok_or_else(invalid)?;
            settings::delete(&c.db, me, &key).await.map_err(|e| CallError::Internal(e.into()))?;
            Ok(Value::None)
        }
        _ => Err(invalid()),
    }
}
