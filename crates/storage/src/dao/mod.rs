//! Plain data access for accounts, alliances, asteroids, bills, bookmarks, bounties, calendar,
//! characters, chat channels, client errors and crashes, contracts, corporations, dynamic items,
//! daily goals, exploration, industry, insurance, items, kill rights, killmails, mail, market,
//! mining ledger, missions, NPE, offices, orgs, repairable-ship recovery, ship SKINs, skills, store, transaction attempts, wars and wallets.
//! Aggregates read and write `game` tables and use typed `sde` and `sde_native`
//! static data; individual headers describe their sources and coverage.
//! This layer has no direct client mirror or wire contract; owning services supply those.
//! Callers own policy, transactions, Outbox effects, refusals, notifications and World.

pub mod access_groups;
pub mod accounts;
pub mod alliances;
pub mod asteroids;
pub mod bills;
pub mod bookmarks;
pub mod bounties;
pub mod calendar;
pub mod characters;
pub mod chat_channels;
pub mod client_errors;
pub mod combat;
pub mod contracts;
pub mod corporations;
pub mod daily_goals;
pub mod dynamic_items;
pub mod exploration;
pub mod fighters;
pub mod industry;
pub mod insurance;
pub mod items;
pub mod jobs;
pub mod kill_rights;
pub mod killmails;
pub mod lua_content;
pub mod lua_store;
pub mod mail;
pub mod mailing_lists;
pub mod map_telemetry;
pub mod market;
pub mod missions;
pub mod npe;
pub mod offices;
pub mod orgs;
pub mod repairable_ship;
pub mod schema_history;
pub mod sde;
pub mod shared_settings;
pub mod ship_adaption;
pub mod ship_skins;
pub mod skills;
pub mod slash;
pub mod sovereignty;
pub mod store;
pub mod trades;
pub mod transaction_attempt;
pub mod wallets;
pub mod wars;
pub mod numeric;pub mod progress;
