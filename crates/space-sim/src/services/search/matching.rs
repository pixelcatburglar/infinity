//! Literal name matching shared by both search RPC projections.
//! Mirrors `eve/client/script/ui/util/searchUtil.py:IsMatch` and search constants;
//! static aliases are prepared by SDE startup, dynamic names remain live inputs.
//! Language-dependent client-side short-query downgrades are not repeated here.

use infinity_core::consts::search::{EXACT_PHRASE, EXACT_PHRASE_ONLY, EXACT_TERMS, LEGACY_ALT_NAME, PARTIAL_TERMS};

pub(super) struct Matcher {
    text: String,
    exact: i64,
    only_alt_name: bool,
}

fn equal(candidate: &str, term: &str) -> bool {
    candidate.chars().flat_map(char::to_lowercase).eq(term.chars())
}

impl Matcher {
    /// The RPC boundary validates the integer mode before constructing a matcher.
    pub(super) fn new(text: &str, exact: i64, only_alt_name: bool) -> Self {
        let text = infinity_sde::localization::normalize_search_name(text);
        Self { text, exact, only_alt_name }
    }

    pub(super) fn only_alt_name(&self) -> bool { self.only_alt_name }

    /// Whitespace separates words; punctuation, `%` and `_` are always literal.
    /// Lowercase comparison streams dynamic names without allocating per candidate.
    pub(super) fn matches(&self, name: &str) -> bool {
        let name = name.trim();
        match self.exact {
            EXACT_PHRASE_ONLY | LEGACY_ALT_NAME => equal(name, &self.text),
            PARTIAL_TERMS => self.text.split_whitespace().all(|term| name.split_whitespace().any(|word| {
                let mut letters = word.chars().flat_map(char::to_lowercase);
                term.chars().all(|ch| letters.next() == Some(ch))
            })),
            EXACT_TERMS => self.text.split_whitespace().all(|term| name.split_whitespace().any(|word| equal(word, term))),
            EXACT_PHRASE => {
                let mut starts = name.split_whitespace();
                loop {
                    let mut words = starts.clone();
                    if self.text.split_whitespace().all(|term| words.next().is_some_and(|word| equal(word, term))) { return true; }
                    if starts.next().is_none() { return false; }
                }
            }
            _ => unreachable!("search mode is validated at the RPC boundary"),
        }
    }
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
