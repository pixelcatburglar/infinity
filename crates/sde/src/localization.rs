//! Immutable English and Chinese text used by dungeon, store and goal metadata.
//! This dataset has no direct client mirror. Callers supply ordered projections
//! from native localization, dungeons, types, market groups and contribution
//! methods. Other languages and unreferenced text are unsupported.

pub struct LocalizedText {
    pub id: i64,
    pub text: Option<String>,
}

pub struct Localization {
    english: Vec<LocalizedText>,
    chinese: Vec<LocalizedText>,
}

impl Localization {
    pub fn from_rows(english: Vec<LocalizedText>, chinese: Vec<LocalizedText>) -> Self {
        Self { english, chinese }
    }

    pub fn english(&self, id: i64) -> Option<&str> {
        self.english.binary_search_by_key(&id, |row| row.id).ok().and_then(|index| self.english[index].text.as_deref())
    }

    pub fn chinese(&self, id: i64) -> Option<&str> {
        self.chinese.binary_search_by_key(&id, |row| row.id).ok().and_then(|index| self.chinese[index].text.as_deref())
    }

    pub fn len(&self) -> usize { self.english.len() + self.chinese.len() }
}
