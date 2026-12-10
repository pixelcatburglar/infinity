//! Frozen upgrade API rows and actor source identity.
//! Mirrors upgrades/client/proto_parsers and fuel/client/data_types. No wire codec
//! or alternative ownership record lives here; epochs belong to sov_systems.
use std::sync::Arc;
use crate::{db::Db, space::World, lua::content::sov_upgrades::Definitions};
#[derive(Clone)]
pub(crate) struct Resources { pub db: Db, pub world: Arc<World>, pub sde: Arc<infinity_sde::Sde> }
#[derive(Clone, Debug)]
pub(crate) struct UpgradeConfiguration { pub type_id: i32, pub online: bool }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstalledUpgrade { pub type_id: i32, pub configured_online: bool, pub power_state: i32 }
#[derive(Clone, Debug)]
pub(crate) struct HubUpgrades { pub hub: i64, pub last_updated: i64, pub definition_version:String, pub upgrades: Vec<InstalledUpgrade> }
#[derive(Clone, Debug)]
pub(crate) struct FuelLevel { pub type_id: i32, pub amount: i64, pub burned_per_hour: i64 }
#[derive(Clone, Debug)]
pub(crate) struct FuelSnapshot { pub last_updated: i64, pub fuels: Vec<FuelLevel> }
#[derive(Clone)]
pub(crate) struct UpgradeEffectsSnapshot {
    pub hub: i64, pub system: i64, pub epoch: i64, pub effects_revision: i64,
    pub definitions: Arc<Definitions>, pub online: Vec<i32>,
    pub site_clocks: Vec<infinity_storage::dao::sov_upgrades::sites::Clock>,
}
/// Public hub.upgrade.PowerState POWER_STATE_OFFLINE.
pub(crate) const OFFLINE: i32 = 1;
/// Public hub.upgrade.PowerState POWER_STATE_ONLINE.
pub(crate) const ONLINE: i32 = 2;
/// Public hub.upgrade.PowerState POWER_STATE_LOW.
pub(crate) const LOW: i32 = 3;
/// Public hub.upgrade.PowerState POWER_STATE_PENDING.
pub(crate) const PENDING: i32 = 4;
