//! Canonical startup projections shared by pure dataset constructors and server DAO decoders.
//! SQL/database types do not cross this boundary; dataset-owned records remain beside their datasets.
pub mod accounting;
pub mod compression;
pub mod contribution_methods;
pub mod corporation_roles;
pub mod crates;
pub mod crimewatch;
pub mod dbuff;
pub mod dogma;
pub mod dynamic_items;
pub mod expert_systems;
pub mod graphic_locations;
pub mod industry;
pub mod legacy_achievements;
pub mod lp_offers;
pub mod map;
pub mod repairable_ship;
pub mod skill_plans;
pub mod space_components;
pub mod typelists;
pub mod types;
pub mod wrecks;
