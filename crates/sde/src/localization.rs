//! Immutable English and Chinese text used by dungeon, store and goal metadata.
//! This dataset has no direct client mirror. Callers supply ordered projections
//! from native localization, dungeons, types, market groups and contribution
//! methods. Other languages and unreferenced text are unsupported.
//! Search aliases mirror `searchUtil.py:IsMatch`: trim and lowercase only;
//! punctuation and internal whitespace remain literal, unlike navigation aliases.

/// Fold queries and stored aliases like the allocation-free streaming matcher.
/// Per-character lowercase must not acquire contextual final-sigma rules.
pub fn normalize_search_name(name: &str) -> String {
    let name = name.trim();
    let mut result = String::with_capacity(name.len());
    result.extend(name.chars().flat_map(char::to_lowercase));
    result
}

/// Build immutable EN/ZH search aliases without expanding public entity rows.
pub(crate) fn search_names(rows: Vec<crate::rows::map::LocationName>) -> Vec<(i64, String)> {
    let mut names: Vec<_> = rows.into_iter().flat_map(|row| {
        row.text.into_iter().flatten().map(move |name| (row.item_id, normalize_search_name(&name)))
    }).collect();
    names.sort_unstable();
    names.dedup();
    names
}

pub struct LocalizedText {
    pub id: i64,
    pub text: Option<String>,
}

pub struct LocalizationLabel { pub label: String, pub message_id: i64 }

pub struct Localization {
    english: Vec<LocalizedText>,
    chinese: Vec<LocalizedText>,
    labels: std::collections::BTreeMap<String, i64>,
}

impl Localization {
    pub fn from_rows(english: Vec<LocalizedText>, chinese: Vec<LocalizedText>) -> Self {
        Self { english, chinese, labels: std::collections::BTreeMap::new() }
    }

    /// Installs the startup projection of native localization label identities.
    pub fn with_labels(mut self, labels: impl IntoIterator<Item = LocalizationLabel>) -> Self {
        self.labels = labels.into_iter().map(|row| (row.label, row.message_id)).collect();
        self
    }

    pub fn message_for_label(&self, label: &str) -> Option<i64> { self.labels.get(label).copied() }

    pub fn english(&self, id: i64) -> Option<&str> {
        self.english.binary_search_by_key(&id, |row| row.id).ok().and_then(|index| self.english[index].text.as_deref())
    }

    pub fn chinese(&self, id: i64) -> Option<&str> {
        self.chinese.binary_search_by_key(&id, |row| row.id).ok().and_then(|index| self.chinese[index].text.as_deref())
    }

    pub fn len(&self) -> usize { self.english.len() + self.chinese.len() }
}
