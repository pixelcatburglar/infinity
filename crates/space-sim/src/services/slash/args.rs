//! Shared parsing and identity resolution for remote GM slash commands.
//! Chat forwards commands to `slash.SlashCmd`; there is no client-side parser mirror.
//! Identity data comes from active game owners and the startup SDE snapshot.
//! Quotes group text but shell escapes and single-quote syntax are not supported.
use super::{slash_error, Client}; use infinity_service::call::CallError;
use infinity_core::messages;
use infinity_core::session::Session;
use {infinity_storage::dao}; use infinity_service::call::db_err;

pub(super) fn tokenize(line: &str) -> Result<Vec<String>, CallError> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for ch in line.chars() {
        match ch {
            '"' => { quoted = !quoted; started = true; }
            ch if ch.is_whitespace() && !quoted => {
                if started { words.push(std::mem::take(&mut word)); started = false; }
            }
            ch => { word.push(ch); started = true; }
        }
    }
    if quoted { return Err(slash_error(messages::gm::GM_ARGS_UNCLOSED_QUOTE.into())); }
    if started { words.push(word); }
    Ok(words)
}

pub(super) fn positive_i64(text: &str) -> Option<i64> {
    text.parse::<i64>().ok().filter(|id| *id > 0)
}

pub(super) struct Args<'a> { values: &'a [String] }
impl<'a> Args<'a> {
    pub(super) fn new(values: &'a [String]) -> Self { Self { values } }
    pub(super) fn required(&self, index: usize) -> Result<&'a str, CallError> {
        self.values.get(index).map(String::as_str).filter(|s| !s.is_empty())
            .ok_or_else(|| slash_error(messages::gm::gm_args_missing(index + 1)))
    }
    pub(super) fn i64(&self, index: usize) -> Result<i64, CallError> {
        let text = self.required(index)?;
        text.parse().map_err(|_| slash_error(messages::gm::gm_args_integer(text)))
    }
    pub(super) fn f64(&self, index: usize) -> Result<f64, CallError> {
        let text = self.required(index)?;
        text.parse::<f64>().ok().filter(|n| n.is_finite())
            .ok_or_else(|| slash_error(messages::gm::gm_args_number(text)))
    }
    pub(super) async fn type_id(&self, c: &Client, index: usize) -> Result<(i32, String), CallError> {
        super::resolve_type(c, self.required(index)?).await
    }
    pub(super) async fn target(&self, c: &Client, index: usize) -> Result<i64, CallError> {
        target(c, self.required(index)?).await
    }
    pub(super) async fn owner(&self, c: &Client, index: usize) -> Result<i64, CallError> {
        owner(c, self.required(index)?).await
    }
}

fn no_character() -> CallError { slash_error(messages::gm::GM_ARGS_NO_CHARACTER.into()) }

pub(super) fn selected_character(session: &Session) -> Result<i64, CallError> {
    session.int("charid").ok_or_else(no_character)
}

pub(super) fn positive_character(session: &Session) -> Result<i64, CallError> {
    let id = selected_character(session)?;
    (id > 0).then_some(id).ok_or_else(no_character)
}

// `solarsystemid2` is the session's canonical system; only a caller who is
// not docked may fall back to `solarsystemid`.
pub(super) fn current_system(session: &Session) -> Option<i64> {
    session.int("solarsystemid2")
        .or_else(|| session.int("stationid").is_none().then(|| session.int("solarsystemid")).flatten())
}

pub(super) async fn target(c: &Client, text: &str) -> Result<i64, CallError> {
    if text.eq_ignore_ascii_case("me") {
        return selected_character(&c.session);
    }
    dao::characters::lookup::find(&c.db, text, text.parse().ok()).await.map_err(db_err)?
        .ok_or_else(|| slash_error(messages::gm::gm_args_unknown_target(text)))
}

pub(super) async fn owner(c: &Client, text: &str) -> Result<i64, CallError> {
    if text.eq_ignore_ascii_case("me") { return target(c, text).await; }
    let id = text.parse::<i64>().ok();
    if let Some(found) = dao::characters::lookup::find(&c.db, text, id).await.map_err(db_err)? { return Ok(found); }
    if let Some(found) = dao::corporations::lookup::find(&c.db, text, id).await.map_err(db_err)? { return Ok(found); }
    if let Some(found) = dao::alliances::lookup::find(&c.db, text, id).await.map_err(db_err)? { return Ok(found); }
    let lower = if id.is_none() { Some(dao::slash::lower_pattern(&c.db, text).await.map_err(db_err)?) } else { None };
    if let Some(row) = c.sde.npc_corporations.iter().find(|row| id.map_or_else(|| row.lower_name.as_deref() == lower.as_deref(), |id| row.corporation_id == id)) { return Ok(row.corporation_id); }
    if let Some(row) = c.sde.factions.iter().find(|row| id.map_or_else(|| row.lower_name.as_deref() == lower.as_deref(), |id| row.faction_id == id)) { return Ok(row.faction_id); }
    Err(slash_error(messages::gm::gm_args_unknown_owner(text)))
}

#[cfg(all(test, feature = "tests-slash"))]
mod tests;
