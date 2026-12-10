//! Immutable NPC corporation records from `sde.crp_npc_corporations`.
//! This dataset has no direct client mirror. Callers supply ordered startup
//! rows and localized search aliases; dynamic member counts and other fields are unsupported.

pub struct NpcCorporation {
    pub corporation_id: i64,
    pub name: Option<String>,
    pub ticker: Option<String>,
    pub lower_name: Option<String>,
    pub upper_ticker: Option<String>,
    pub description: Option<String>,
    pub tax_rate: Option<f64>,
    pub ceo_id: Option<i64>,
    pub station_id: Option<i64>,
    pub race_id: Option<i64>,
    pub faction_id: Option<i64>,
    pub member_limit: Option<i64>,
}

pub struct NpcCorporations {
    rows: Vec<NpcCorporation>,
    names: Vec<(i64, String)>,
}

impl NpcCorporations {
    pub fn from_rows(rows: Vec<NpcCorporation>) -> Self { Self { rows, names: Vec::new() } }

    /// Attach literal EN/ZH aliases during startup, without changing owner rows.
    pub fn with_names(mut self, rows: Vec<crate::rows::map::LocationName>) -> Self {
        self.names = crate::localization::search_names(rows);
        self
    }
    pub fn names(&self) -> impl Iterator<Item = (i64, &str)> {
        self.names.iter().map(|(id, name)| (*id, name.as_str()))
    }

    pub fn get(&self, id: i64) -> Option<&NpcCorporation> {
        self.rows.binary_search_by_key(&id, |row| row.corporation_id).ok().map(|index| &self.rows[index])
    }

    pub fn iter(&self) -> impl Iterator<Item = &NpcCorporation> { self.rows.iter() }
    pub fn len(&self) -> usize { self.rows.len() }
}
