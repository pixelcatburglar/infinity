//! Immutable first-party SKIN definitions from native static data.
//! `shipskins/static.py` defines regional visibility, hulls and license fields.
//! `ordinary_skins` yields the complete region-visible non-structure grant set.
//! Runtime ownership, structures and single-use activation are not handled here.

/// Serenity region identifier from `shipskins/static.py:160`.
const SERENITY_REGION: &str = "optic";
/// Permanent license duration in `panelShipAvailableSkinLicenses.py`.
const PERMANENT_SKIN_DURATION: i32 = -1;

pub struct Skin {
    pub skin_id: i32,
    pub type_ids: Vec<i32>,
    pub is_structure_skin: bool,
    pub visible_serenity: bool,
    pub visible_tranquility: bool,
}

pub struct License {
    pub license_type_id: i32,
    pub skin_id: i32,
    pub duration_days: i32,
    pub is_single_use: bool,
}

pub struct ShipSkins {
    skins: Vec<Skin>,
    licenses: Vec<License>,
}

impl Skin {
    pub fn supports(&self, type_id: i32) -> bool {
        self.type_ids.contains(&type_id)
    }

    pub fn visible(&self, region: &str) -> bool {
        if region == SERENITY_REGION { self.visible_serenity } else { self.visible_tranquility }
    }
}

impl License {
    pub fn is_permanent(&self) -> bool {
        self.duration_days == PERMANENT_SKIN_DURATION
    }
}

impl ShipSkins {
    pub fn from_rows(skins: Vec<Skin>, licenses: Vec<License>) -> Self {
        Self { skins, licenses }
    }

    pub fn skin(&self, id: i32) -> Option<&Skin> {
        self.skins.binary_search_by_key(&id, |skin| skin.skin_id).ok().map(|i| &self.skins[i])
    }

    pub fn license(&self, type_id: i32) -> Option<&License> {
        self.licenses.iter().find(|license| license.license_type_id == type_id)
    }

    pub fn licenses(&self) -> impl Iterator<Item = &License> {
        self.licenses.iter()
    }

    /// Ordinary non-structure SKINs visible in `region`: the complete ascending,
    /// duplicate-free grant set for bulk administration, not the license-item subset.
    pub fn ordinary_skins<'a>(&'a self, region: &'a str) -> impl Iterator<Item = &'a Skin> {
        let mut seen = None;
        self.skins.iter().filter(move |skin| {
            let duplicate = seen == Some(skin.skin_id);
            seen = Some(skin.skin_id);
            !duplicate && !skin.is_structure_skin && skin.visible(region)
        })
    }
}

#[cfg(test)] mod tests;
