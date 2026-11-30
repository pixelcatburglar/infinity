//! Runtime-coupled persistence and server-owned cross-domain database fixtures.
//! Plain independent persistence lives in `infinity_storage::dao`.

#[cfg(test)]
pub(crate) mod accounts;
#[cfg(test)]
pub(crate) mod asteroids;
#[cfg(test)]
pub(crate) mod bills;
#[cfg(test)]
pub(crate) mod characters;
#[cfg(test)]
pub(crate) mod daily_goals;
#[cfg(test)]
pub(crate) mod fighters;
#[cfg(test)]
pub(crate) mod items;
#[cfg(test)]
pub(crate) mod jobs;
#[cfg(test)]
pub(crate) mod killmails;
#[cfg(test)]
pub(crate) mod lua_content;
#[cfg(test)]
pub(crate) mod lua_store;
#[cfg(test)]
pub(crate) mod mailing_lists;
#[cfg(test)]
pub(crate) mod map_telemetry;
#[cfg(test)]
pub(crate) mod market;
pub(crate) mod npc_bounties;
pub(crate) mod mining_ledger;
pub(crate) mod progress;
#[cfg(test)]
pub(crate) mod repairable_ship;
#[cfg(test)]
pub(crate) mod sde;
#[cfg(test)]
pub(crate) mod shared_settings;
#[cfg(test)]
pub(crate) mod ship_adaption;
#[cfg(test)]
pub(crate) mod ship_skins;
#[cfg(test)]
pub(crate) mod skills;
pub(crate) mod sovereignty;
#[cfg(test)]
pub(crate) mod wallets;
#[cfg(test)]
pub(crate) mod wars;

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-effects", feature = "tests-inventory", feature = "tests-lua", feature = "tests-runtime", feature = "tests-services", feature = "tests-ships", feature = "tests-slash", feature = "tests-social", feature = "tests-space", feature = "tests-storage")))]
pub(crate) mod tests;
