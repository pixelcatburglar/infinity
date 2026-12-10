//! Static-data projections used to construct immutable startup datasets from typed SDE and selected native sources, including compression mappings, type lists, graphic locations and expert-system definitions.
//! This DAO has no direct client mirror; consumers include
//! `eve/common/script/dogma/baseDogmaLocation.py:1960-1967`,
//! `dogma/effects/modifiers.py:8-140`, `dogma/const.py:7-51`,
//! `eve/client/script/remote/michelle.py:491-532` and
//! `eve/client/script/parklife/autopilot.py:260-261,329-332`.
//! Expert-system rows come from `sde_native.expertsystems`; validation belongs to `sde::expert_systems`.
//! Sovereignty Hub components, crimewatch `enforceCriminalFlag` rows and space component rows come from `sde_native.spacecomponentsbytype`; campaigns and nodes are not loaded.
//! Repairable-ship recovery FSD configuration comes from `sde_native.repairabletypesconfig`,
//! `sde_native.typerefurbishedcomponentconfig` and `sde_native.unrepairableitemsconfig`.
//! Other SDE tables remain with their existing consumers until migrated.
//! Command-burst modifier collections come from `sde_native.dbuffcollections`.
//! The retail price and LP offer snapshots are the exceptions: they project `game.retail_prices` and `game.lp_offers` once at startup, the former after the startup upsert.
//! Rapid licences and Alpha clone caps are startup-only native skill catalogues.
//! Space-agent type and scene metadata come from `sde_native.agentsinspace`.
pub mod agents_in_space;
pub mod rapid_licences;
pub mod clone_grades;
pub mod crates;
pub mod corporation_roles;
pub mod characters;
pub mod compression;
pub mod contribution_methods;
pub mod corporations;
pub mod dbuff;
pub mod dogma;
pub mod dungeons;
pub mod dynamic_items;
pub mod expert_systems;
pub mod accounting;
pub mod factions;
pub mod graphic_locations;
pub mod industry;
pub mod localization;
pub mod legacy_achievements;
pub mod lp_offers;
pub mod map;
pub mod missions;
pub mod prices;
pub mod repairable_ship;
pub mod ship_skins;
pub mod skill_plans;
pub mod crimewatch;
pub mod space_components;
pub mod store;
pub mod sov_resources;
pub mod soul_bound;
pub mod types;
pub mod typelists;
pub mod wrecks;
