//! Item loading, inventory, creation, transfers, quantities, positions, charges,
//! ship, stance, clone, combat, dogma, fitting, hacking, mining, service-life and social persistence.
//! Sources include `game.items`, `game.characters`, `game.module_charges`,
//! `game.pending_reloads`, `game.weapon_banks`, `game.fittings`, `game.blueprints`,
//! `game.industry_jobs`, `game.market_orders`, `game.corp_item_locks`, vote-case
//! item reservations on `game.corp_vote_cases`, `game.item_service_life` and SDE type,
//! attribute and station data.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Policy, transactions, refusals, notifications and World are caller concerns.

pub mod assets;
pub mod alsc_logs;
pub mod brain;
pub mod boarding;
pub mod charges;
pub mod crates;
pub mod clones;
pub mod combat;
pub mod corporation_locks;
pub mod creation;
pub mod deliveries;
pub mod dogma;
pub mod drones;
pub mod fighters;
pub mod fit;
pub mod fitting;
pub mod hacking;
pub mod inventory;
pub mod loading;
pub mod loot_rights;
pub mod loyalty;
pub mod mining;
pub mod npc_loot;
pub mod parent_locks;
pub mod pending_reloads;
pub mod persistent_debris;
pub mod positions;
pub mod quantities;
pub mod repair;
pub mod reservations;
pub mod repairable_ship;
pub mod salvage;
pub mod secure_containers;
pub mod service_life;
pub mod ship;
pub mod ship_appearance;
pub mod ship_assembly;
pub mod ship_configuration;
pub mod ship_dirt;
pub mod ship_kill_counts;
pub mod ship_stance;
pub mod space_items;
pub mod space_ships;
pub mod skills;
pub mod social;
pub mod soul_bound;
pub mod sovereignty;
pub mod sov_upgrades;
pub mod transfers;
