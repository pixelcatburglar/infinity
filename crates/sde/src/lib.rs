//! Immutable startup game datasets, canonical projections and pure parsers.
//! Sources are typed/native SDE, operator catalogues and explicitly supplied authored policy.
//! Runtime SQL, async loading, game state and fitting/inventory policy belong to the server.
pub mod accounting;
pub mod achievement_policy;
pub mod agents_in_space;
pub mod characters;
pub mod clone_grades;
pub mod compression;
pub mod contribution_methods;
pub mod corporation_roles;
pub mod corporations;
pub mod crates;
pub mod crimewatch;
pub mod dbuff;
pub mod dogma;
pub mod dungeons;
pub mod dynamic_items;
pub mod expert_systems;
pub mod factions;
pub mod graphic_locations;
pub mod industry;
pub mod localization;
pub mod legacy_achievements;
pub mod lp_offers;
pub mod map;
pub mod missions;
pub mod prices;
pub mod rapid_licences;
pub mod repairable_ship;
pub mod rookie_fits;
pub mod rows;
pub mod ship_skins;
pub mod ship_stances;
pub mod skill_plans;
pub mod sovereignty;
pub mod sov_resources;
pub mod soul_bound;
pub mod space_components;
pub mod store;
pub mod super_weapons;
pub mod typelists;
pub mod types;
pub mod wrecks;

use std::sync::Arc;

/// Existing World wire policy for celestial radii missing from both SDE rows.
const CELESTIAL_FALLBACK_RADIUS: f64 = 1000.0;

/// Fully constructed read-only static data, published by the server after startup validation.
pub struct Sde {
    pub agents_in_space: agents_in_space::AgentsInSpace,
    pub achievements: infinity_content::achievements::Achievements,
    pub achievement_policy: achievement_policy::Definitions,
    pub legacy_achievements: legacy_achievements::Definitions,
    pub character_titles: infinity_content::character_titles::Titles,
    pub contribution_methods: contribution_methods::ContributionMethods,
    pub types: types::Types,
    pub crates: crates::Crates,
    pub crimewatch: crimewatch::Crimewatch,
    pub space_components: space_components::SpaceComponents,
    pub compression: compression::Compression,
    pub dogma: dogma::Dogma,
    pub dbuffs: dbuff::Dbuffs,
    pub dynamic_items: dynamic_items::DynamicItems,
    pub expert_systems: expert_systems::ExpertSystems,
    pub skill_plans: skill_plans::SkillPlans,
    pub accounting: accounting::Accounting,
    pub map: map::Map,
    pub missions: missions::Missions,
    pub graphic_locations: graphic_locations::GraphicLocations,
    pub dungeons: dungeons::Dungeons,
    pub factions: factions::Factions,
    pub corporation_roles: corporation_roles::CorporationRoles,
    pub npc_corporations: corporations::NpcCorporations,
    pub localization: localization::Localization,
    pub wrecks: wrecks::Wrecks,
    pub industry: industry::Industry,
    pub store: store::Store,
    pub ship_skins: ship_skins::ShipSkins,
    pub characters: characters::Characters,
    pub rookie_fits: Arc<rookie_fits::RookieFits>,
    pub typelists: typelists::TypeLists,
    pub prices: prices::Prices,
    pub lp_offers: lp_offers::LpOffers,
    pub repairable_ship: repairable_ship::RepairableShip,
    pub sovereignty: sovereignty::Sovereignty,
    pub sov_resources: sov_resources::Resources,
    pub super_weapons: super_weapons::SuperWeapons,
    pub soul_bound: soul_bound::SoulBound,
    pub rapid_licences: rapid_licences::RapidLicences,
    pub clone_grades: clone_grades::CloneGrades,
}
impl Sde {
    pub fn celestial_radius(&self, celestial: &map::Celestial) -> f32 {
        celestial.radius.or_else(|| celestial.type_id.and_then(|id| i32::try_from(id).ok())
            .and_then(|id| self.types.get(id)).and_then(|ty| ty.radius))
            .unwrap_or(CELESTIAL_FALLBACK_RADIUS) as f32
    }
    /// Mirrors the client's non-tradable and soulbound type-list checks.
    pub fn is_tradable(&self, type_id: i32) -> bool {
        let data = self.types.get(type_id);
        self.typelists.is_tradable(type_id, data.and_then(|ty| ty.group_id), data.and_then(|ty| ty.category_id))
    }
}

/// Explicit shared fixtures, excluded from default production builds.
#[cfg(feature = "test-support")]
pub mod testing;
