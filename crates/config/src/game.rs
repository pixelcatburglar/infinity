//! Game policy snapshot, sourced from server defaults and operator TOML.
//! Client-computed rules and SDE data are not configurable here.

use anyhow::Result;
use serde::Deserialize;

#[path = "economy.rs"]
pub mod economy;
#[path = "world.rs"]
pub mod world;
#[path = "social.rs"]
pub mod social;
#[path = "expert_systems.rs"]
pub mod expert_systems;
#[path = "gm.rs"]
pub mod gm;
#[path = "daily_goals.rs"]
pub mod daily_goals;
#[path = "repairable_ship.rs"]
pub mod repairable_ship;
#[path = "projects.rs"]
pub mod projects;
#[path = "fitting.rs"]
pub mod fitting;
#[path = "safe_logoff.rs"]
pub mod safe_logoff;

pub(super) fn duration(key: &str, value: i64, unit: i64, future: bool) -> Result<()> {
    let ticks = value.checked_mul(unit);
    anyhow::ensure!(ticks.is_some_and(|ticks| !future || infinity_core::time::filetime_now().checked_add(ticks).is_some()),
        "{key}={value} exceeds the representable duration or deadline");
    Ok(())
}

fn positive_duration(key: &str, value: i64, unit: i64) -> Result<()> {
    anyhow::ensure!(value > 0, "{key} must be positive");
    duration(key, value, unit, true)
}

fn milliseconds(key: &str, seconds: i64) -> Result<()> {
    let deadline = seconds.checked_mul(infinity_core::time::seconds_to_ms(1.0) as i64)
        .and_then(|interval| infinity_core::time::now_ms().checked_add(interval));
    anyhow::ensure!(deadline.is_some(), "{key}={seconds} exceeds the representable duration or deadline");
    Ok(())
}

/// Server substitute for wreck salvage yields, which do not ship with the client.
#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SalvageConfig {
    /// Server substitute: one random published salvage-material stack per successful wreck salvage because no yield table ships.
    pub salvage_material_stacks: u32,
    /// Server substitute salvage stack minimum.
    pub salvage_quantity_min: u32,
    /// Server substitute salvage stack maximum.
    pub salvage_quantity_max: u32,
}

impl Default for SalvageConfig {
    fn default() -> Self {
        Self { salvage_material_stacks: 1, salvage_quantity_min: 1, salvage_quantity_max: 3 }
    }
}

impl SalvageConfig {
    fn validate(&self) -> Result<()> {
        anyhow::ensure!(self.salvage_material_stacks > 0, "salvage.salvage_material_stacks={} must be positive", self.salvage_material_stacks);
        anyhow::ensure!(self.salvage_quantity_min > 0, "salvage.salvage_quantity_min={} must be positive", self.salvage_quantity_min);
        anyhow::ensure!(self.salvage_quantity_max >= self.salvage_quantity_min, "salvage.salvage_quantity_max={} must be at least the minimum", self.salvage_quantity_max);
        Ok(())
    }
}

/// Immutable gameplay policy captured at startup.
#[derive(Default, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GameConfig {
    /// Bounty and kill-right policy.
    pub bounty: super::bounty::BountyConfig,
    /// Map history retention and maintenance policy.
    pub map: super::map::MapConfig,
    /// Resource policy for permanent shared settings.
    pub shared_settings: super::shared_settings::SharedSettingsConfig,
    /// Accounts policy.
    pub accounts: economy::AccountsConfig,
    /// Characters policy.
    pub characters: economy::CharactersConfig,
    /// Market policy.
    pub market: economy::MarketConfig,
    /// Direct trade policy.
    pub trade: economy::TradeConfig,
    /// Store policy.
    pub store: economy::StoreConfig,
    /// Industry policy.
    pub industry: economy::IndustryConfig,
    /// Station repair policy.
    pub repair: economy::RepairConfig,
    /// Station multi-fitting batch policy.
    pub fitting: fitting::FittingConfig,
    /// Missions policy.
    pub missions: world::MissionsConfig,
    /// Standings policy.
    pub standings: world::StandingsConfig,
    /// Combat policy.
    pub combat: world::CombatConfig,
    /// Actor-timed safe ship logoff policy.
    pub safe_logoff: safe_logoff::SafeLogoffConfig,
    /// Npc policy.
    pub npc: world::NpcConfig,
    /// Crimewatch policy.
    pub crimewatch: world::CrimewatchConfig,
    /// Mining policy.
    pub mining: world::MiningConfig,
    /// Salvage yield policy.
    pub salvage: SalvageConfig,
    /// Exploration policy.
    pub exploration: world::ExplorationConfig,
    /// Fleet seat retention policy.
    pub fleets: social::FleetsConfig,
    /// Corporations policy.
    pub corporations: social::CorporationsConfig,
    /// Contracts policy.
    pub contracts: social::ContractsConfig,
    /// Clones policy.
    pub clones: social::ClonesConfig,
    /// Mail policy.
    pub mail: social::MailConfig,
    /// Calendar policy.
    pub calendar: social::CalendarConfig,
    /// Space policy.
    pub space: social::SpaceConfig,
    /// Expert-system client feature advertisement policy.
    pub expert_systems: expert_systems::ExpertSystemsConfig,
    /// GM spawn policy.
    pub gm: gm::GmConfig,
    /// Daily goals runtime policy.
    pub daily_goals: daily_goals::DailyGoalsConfig,
    /// Repairable-ship recovery payment, delivery and withdrawal policy.
    pub repairable_ship: repairable_ship::RepairableShipConfig,
    /// Corporation project operational capacity and creation replay policy.
    pub projects: projects::ProjectsConfig,
    /// Durable progress receipt retry policy.
    pub progress: super::progress::ProgressConfig,
}

impl GameConfig {
    pub fn validate(&self, progress_log_size: usize) -> Result<()> {
        self.bounty.validate()?;
        self.map.validate()?;
        self.shared_settings.validate()?;
        self.accounts.validate()?;
        self.characters.validate()?;
        self.market.validate()?;
        self.trade.validate()?;
        self.store.validate()?;
        self.industry.validate()?;
        self.repair.validate()?;
        self.fitting.validate()?;
        self.missions.validate()?;
        self.standings.validate()?;
        self.safe_logoff.validate()?;
        self.combat.validate()?;
        self.npc.validate()?;
        self.crimewatch.validate()?;
        self.mining.validate(progress_log_size)?;
        self.salvage.validate()?;
        self.exploration.validate()?;
        self.fleets.validate()?;
        self.corporations.validate()?;
        self.contracts.validate()?;
        self.clones.validate()?;
        self.mail.validate()?;
        self.calendar.validate()?;
        self.space.validate()?;
        self.daily_goals.validate()?;
        self.repairable_ship.validate()?;
        self.projects.validate()?;
        self.gm.validate()?;
        self.progress.validate()?;
        Ok(())
    }
}
