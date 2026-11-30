//! Destination grammar for `slash_command.py` and GM menu `/tr me` forms.
//! Inputs follow target selection in the shared transport entry; vectors are
//! finite metres. Embedded `noblock` is not supported.
use super::{slash_error, messages}; use infinity_service::call::CallError;

#[derive(Debug, PartialEq)]
pub(super) enum Base {
    Location(String),
    Bookmark(i64),
    Position([f64; 3]),
    SelfPosition,
}

#[derive(Debug, PartialEq)]
pub(super) struct Request {
    pub base: Base,
    pub offset: Option<[f64; 3]>,
}

fn usage() -> CallError { slash_error(messages::gm::GM_TELEPORT_USAGE.into()) }

fn tag<'a>(word: &'a str, prefix: &str) -> Option<&'a str> {
    word.get(..prefix.len()).filter(|head| head.eq_ignore_ascii_case(prefix))?;
    word.get(prefix.len()..)
}

fn vector<'a>(parts: impl Iterator<Item = &'a str>) -> Result<[f64; 3], CallError> {
    let mut parts = parts;
    let mut result = [0.0; 3];
    for value in &mut result {
        *value = parts.next().and_then(|s| s.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).ok_or_else(usage)?;
    }
    if parts.next().is_some() { return Err(usage()); }
    Ok(result)
}

pub(super) fn parse(args: &[String]) -> Result<Request, CallError> {
    let mut words = args;
    if words.last().is_some_and(|s| s.eq_ignore_ascii_case("noblock")) { words = &words[..words.len() - 1]; }
    if words.len() > 1 && words[0].eq_ignore_ascii_case("me") { words = &words[1..]; }
    if words.is_empty() || words.iter().any(|s| s.eq_ignore_ascii_case("noblock") || s.is_empty()) { return Err(usage()); }
    let mut offset = None;
    if let Some(value) = words.last().and_then(|s| tag(s, "offset=")) {
        offset = Some(vector(value.split(','))?);
        words = &words[..words.len() - 1];
    }
    if words.is_empty() { return Ok(Request { base: Base::SelfPosition, offset }); }
    let base = if words.len() == 1 {
        let word = &words[0];
        if let Some(value) = tag(word, "pos=") {
            Base::Position(vector(value.split(','))?)
        } else if let Some(value) = ["bm=", "bm:", "bookmark=", "bookmark:"].iter().find_map(|prefix| tag(word, prefix)) {
            Base::Bookmark(value.parse().ok().filter(|id| *id > 0).ok_or_else(usage)?)
        } else {
            if word.contains('=') || word.parse::<f64>().is_ok() && word.parse::<i64>().ok().filter(|id| *id > 0).is_none() { return Err(usage()); }
            Base::Location(word.clone())
        }
    } else if words.iter().all(|word| word.parse::<f64>().is_ok()) {
        Base::Position(vector(words.iter().map(String::as_str))?)
    } else {
        if words[0].parse::<f64>().is_ok() || words.iter().any(|word| word.contains('=') || tag(word, "bm:").is_some() || tag(word, "bookmark:").is_some()) { return Err(usage()); }
        Base::Location(words.join(" "))
    };
    if matches!(base, Base::Position(_)) && offset.is_some() { return Err(usage()); }
    Ok(Request { base, offset })
}
