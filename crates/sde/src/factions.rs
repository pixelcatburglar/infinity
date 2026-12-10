//! Immutable faction records from `sde.chr_factions`, including home systems.
//! This dataset has no direct client mirror. Dynamic faction state and other
//! faction fields are unsupported; callers supply ordered startup rows and EN/ZH search aliases.

pub struct Faction {
    pub faction_id: i64,
    pub name: Option<String>,
    pub lower_name: Option<String>,
    pub corporation_id: Option<i64>,
    pub solar_system_id: Option<i64>,
}

pub struct Factions {
    rows: Vec<Faction>,
    names: Vec<(i64, String)>,
}

impl Factions {
    pub fn from_rows(rows: Vec<Faction>) -> Self { Self { rows, names: Vec::new() } }

    /// Attach literal EN/ZH aliases during startup, without changing faction rows.
    pub fn with_names(mut self, rows: Vec<crate::rows::map::LocationName>) -> Self {
        self.names = crate::localization::search_names(rows);
        self
    }
    pub fn names(&self) -> impl Iterator<Item = (i64, &str)> {
        self.names.iter().map(|(id, name)| (*id, name.as_str()))
    }

    pub fn get(&self, id: i64) -> Option<&Faction> {
        self.rows.binary_search_by_key(&id, |row| row.faction_id).ok().map(|index| &self.rows[index])
    }

    pub fn iter(&self) -> impl Iterator<Item = &Faction> { self.rows.iter() }
    pub fn len(&self) -> usize { self.rows.len() }
}
