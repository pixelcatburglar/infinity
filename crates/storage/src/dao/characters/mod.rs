//! Character creation, selection, membership, roles, attributes, clones, ship and
//! location, Crimewatch, standings, identity, contacts and social data persistence.
//! Sources include `game.characters`, `game.items`, `game.corporations`, `game.corp_titles`,
//! `game.jump_clones`, `game.char_notes`, `game.char_contacts`, `game.char_blocked`,
//! `game.standings` and SDE owner, station and map data.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Policy, transactions, refusals, notifications and World are caller concerns.

pub mod attributes;
pub mod clones;
pub mod contacts;
pub mod creation;
pub mod crimewatch;
pub mod lookup;
pub mod jump_timers;
pub mod members;
pub mod newbie;
pub mod npc_control;
pub mod persistence;
pub mod roles;
pub mod routing;
pub mod selection;
pub mod social;
pub mod ship;
pub mod standings;
