//! Connection-local language changes for `authentication.SetLanguageID`.
//! Mirrors `eve/client/script/parklife/gameui.py::SetLanguage`; the login
//! snapshot and live session share the normalized language so session rebuilding
//! retains it. No database is used; preferences do not survive a new login and
//! this service does not load client language resources or authenticate users.
use crate::client::Client;
use infinity_core::messages;
use infinity_service::call::{notify_error, Call, CallResult};
use marshal::Value;

/// Server language-token policy: ASCII alphabetic identifiers of 2 through 8 bytes.
const LANGUAGE_LENGTH: std::ops::RangeInclusive<usize> = 2..=8;

pub(super) fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if (call.service, call.method) != ("authentication", "SetLanguageID") { return None; }
    Some(set_language(c, call))
}

fn set_language(c: &mut Client, call: &Call<'_>) -> CallResult {
    if c.login.user_id <= 0 {
        return Err(notify_error(messages::authentication::AUTH));
    }
    let [argument] = call.args else {
        return Err(notify_error(messages::authentication::INVALID));
    };
    let language = argument.as_text()
        .filter(|language| LANGUAGE_LENGTH.contains(&language.len()) && language.bytes().all(|byte| byte.is_ascii_alphabetic()))
        .filter(|_| matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()))
        .ok_or_else(|| notify_error(messages::authentication::INVALID))?;
    let language = language.to_ascii_uppercase();
    c.change_session(vec![("languageID", Value::str(&language))]);
    c.login.language_id = language;
    Ok(Value::None)
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
