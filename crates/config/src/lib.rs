//! Operator configuration and immutable game-policy snapshot, including client telemetry.
//! Documented operational settings may be overridden by environment variables.
//! No runtime reload is supported.

pub mod deployment;
pub mod bounty;
pub mod game;
pub mod map;
pub mod scheduler;
pub mod lua;
pub mod progress;
pub mod shared_settings;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;
use std::sync::OnceLock;
use game::GameConfig;

/// Nested game settings; legacy game sections remain at the root.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NestedGameConfig {
    pub daily_goals: game::daily_goals::DailyGoalsConfig,
    pub projects: game::projects::ProjectsConfig,
    pub fitting: game::fitting::FittingConfig,
    pub safe_logoff: game::safe_logoff::SafeLogoffConfig,
}

/// Strict root schema. Game fields are explicit because serde flatten cannot
/// reliably enforce deny_unknown_fields at both the root and nested levels.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: deployment::ServerConfig,
    pub database: deployment::DatabaseConfig,
    pub development: deployment::DevelopmentConfig,
    pub logging: deployment::LoggingConfig,
    pub telemetry: deployment::TelemetryConfig,
    pub chat: deployment::ChatConfig,
    pub images: deployment::ImagesConfig,
    pub gateway: deployment::GatewayConfig,
    pub cdn: deployment::CdnConfig,
    pub scheduler: scheduler::SchedulerConfig,
    pub lua: lua::LuaConfig,
    pub bounty: bounty::BountyConfig,
    pub map: map::MapConfig,
    pub shared_settings: shared_settings::SharedSettingsConfig,
    pub game: NestedGameConfig,
    pub progress: progress::ProgressConfig,
    pub accounts: game::economy::AccountsConfig,
    pub characters: game::economy::CharactersConfig,
    pub market: game::economy::MarketConfig,
    pub trade: game::economy::TradeConfig,
    pub repair: game::economy::RepairConfig,
    pub repairable_ship: game::repairable_ship::RepairableShipConfig,
    pub store: game::economy::StoreConfig,
    pub missions: game::world::MissionsConfig,
    pub standings: game::world::StandingsConfig,
    pub combat: game::world::CombatConfig,
    pub npc: game::world::NpcConfig,
    pub crimewatch: game::world::CrimewatchConfig,
    pub mining: game::world::MiningConfig,
    pub salvage: game::SalvageConfig,
    pub exploration: game::world::ExplorationConfig,
    pub industry: game::economy::IndustryConfig,
    pub fleets: game::social::FleetsConfig,
    pub corporations: game::social::CorporationsConfig,
    pub contracts: game::social::ContractsConfig,
    pub clones: game::social::ClonesConfig,
    pub mail: game::social::MailConfig,
    pub calendar: game::social::CalendarConfig,
    pub space: game::social::SpaceConfig,
    pub expert_systems: game::expert_systems::ExpertSystemsConfig,
    pub gm: game::gm::GmConfig,
    #[serde(skip)]
    source: String,
}

// The file location is metadata, not part of the resolved configuration.
impl PartialEq for Config {
    fn eq(&self, other: &Self) -> bool {
        self.server == other.server
            && self.database == other.database
            && self.development == other.development
            && self.logging == other.logging
            && self.telemetry == other.telemetry
            && self.chat == other.chat
            && self.images == other.images
            && self.gateway == other.gateway
            && self.cdn == other.cdn
            && self.scheduler == other.scheduler
            && self.lua == other.lua
            && self.bounty == other.bounty
            && self.progress == other.progress
            && self.map == other.map
            && self.shared_settings == other.shared_settings
            && self.game == other.game
            && self.accounts == other.accounts
            && self.characters == other.characters
            && self.market == other.market
            && self.trade == other.trade
            && self.store == other.store
            && self.repair == other.repair
            && self.repairable_ship == other.repairable_ship
            && self.missions == other.missions
            && self.standings == other.standings
            && self.combat == other.combat
            && self.npc == other.npc
            && self.crimewatch == other.crimewatch
            && self.mining == other.mining
            && self.salvage == other.salvage
            && self.exploration == other.exploration
            && self.industry == other.industry
            && self.fleets == other.fleets
            && self.corporations == other.corporations
            && self.contracts == other.contracts
            && self.clones == other.clones
            && self.mail == other.mail
            && self.calendar == other.calendar
            && self.space == other.space
            && self.expert_systems == other.expert_systems
            && self.gm == other.gm
    }
}

impl Config {
    pub fn load(progress_log_size: usize) -> Result<Self> {
        let path = std::env::var_os("CONFIG").unwrap_or_else(|| "./config.toml".into());
        Self::load_with(progress_log_size, Path::new(&path), |key| {
            std::env::var_os(key).map(|value| value.to_string_lossy().into_owned())
        })
    }

    /// Resolve one file and documented environment overrides without mutating
    /// process environment, so callers can exercise the same loader deterministically.
    fn load_with(progress_log_size: usize, path: &Path, env: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let (mut config, source) = match std::fs::read_to_string(path) {
            Ok(contents) => {
                let config = serde_path_to_error::deserialize(toml::Deserializer::new(&contents))
                    .map_err(|error| {
                        let parsed = contents.parse::<toml::Value>();
                        let message = error.inner().message();
                        let reason = if parsed.is_err() {
                            "invalid TOML syntax"
                        } else if message.starts_with("unknown field ") {
                            message
                        } else if message.starts_with("invalid type") {
                            "invalid type"
                        } else if message.starts_with("invalid length") {
                            "invalid length"
                        } else {
                            "invalid value"
                        };
                        let value = parsed.ok().and_then(|root| {
                            let mut current = &root;
                            for segment in error.path() {
                                current = match segment {
                                    serde_path_to_error::Segment::Map { key } => current.get(key.as_str())?,
                                    serde_path_to_error::Segment::Seq { index } => current.get(*index)?,
                                    _ => return None,
                                };
                            }
                            match current {
                                toml::Value::Integer(value) => Some(value.to_string()),
                                toml::Value::Float(value) => Some(value.to_string()),
                                toml::Value::Boolean(value) => Some(value.to_string()),
                                _ => None,
                            }
                        });
                        match value {
                            Some(value) => anyhow::anyhow!("invalid configuration {} at {}: {reason}: {value}", path.display(), error.path()),
                            None => anyhow::anyhow!("invalid configuration {} at {}: {reason}", path.display(), error.path()),
                        }
                    })?;
                (config, path.display().to_string())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Self::default(), "defaults".to_owned()),
            Err(error) => return Err(error).with_context(|| format!("reading configuration {}", path.display())),
        };
        config.source = source;
        macro_rules! override_env {
            ($key:literal, $field:expr) => {
                if let Some(value) = env($key) {
                    $field = value.parse().map_err(|_| anyhow::anyhow!("invalid {}: {:?}", $key, value))?;
                }
            };
        }
        macro_rules! secret_env {
            ($key:literal, $field:expr) => {
                if let Some(value) = env($key) { $field = value; }
            };
        }
        override_env!("BIND", config.server.bind);
        override_env!("PUBLIC_HOST", config.server.public_host);
        override_env!("NODE_ID", config.server.node_id);
        override_env!("SYSTEM_CAPACITY", config.server.system_capacity);
        override_env!("MACHO_VERSION", config.server.macho_version);
        override_env!("BOOT_VERSION", config.server.boot_version);
        override_env!("BOOT_BUILD", config.server.boot_build);
        override_env!("BOOT_CODENAME", config.server.boot_codename);
        override_env!("BOOT_REGION", config.server.boot_region);
        override_env!("RUST_LOG", config.logging.filter);
        override_env!("LOG_DIR", config.logging.dir);
        override_env!("DATABASE_HOST", config.database.host);
        override_env!("DATABASE_PORT", config.database.port);
        override_env!("DATABASE_USER", config.database.user);
        override_env!("DATABASE_NAME", config.database.name);
        override_env!("DATABASE_POOL_SIZE", config.database.pool_size);
        override_env!("DATABASE_SCHEMA_DOWNGRADE_GUARD", config.database.schema_downgrade_guard);
        override_env!("DATABASE_LOSS_TOLERANT_ASYNC_COMMIT", config.database.loss_tolerant_async_commit);
        override_env!("CHAT_BIND", config.chat.bind);
        override_env!("CHAT_DOMAIN", config.chat.domain);
        override_env!("IMAGE_BIND", config.images.bind);
        override_env!("IMAGE_PORT", config.images.port);
        override_env!("IMAGE_DIR", config.images.dir);
        override_env!("IMAGE_UPSTREAM", config.images.upstream);
        override_env!("GATEWAY_BIND", config.gateway.bind);
        override_env!("GATEWAY_NOTICE_QUEUE_CAPACITY", config.gateway.notice_queue_capacity);
        override_env!("CDN_BIND", config.cdn.bind);
        override_env!("GM_PERFORMANCE_TESTING", config.gm.performance_testing);
        override_env!("SPACE_IDLE_UNLOAD_SECS", config.space.idle_unload_secs);
        override_env!("SPACE_LOADED_SNAPSHOT_FAILURE_PERIODS", config.space.loaded_snapshot_failure_periods);
        override_env!("PROGRESS_PERMANENT_RETRY_LIMIT", config.progress.permanent_retry_limit);
        if let Some(value) = env("LUA_CONTENT_DATA_DIR") { config.lua.content_data_dir = Some(value); }
        override_env!("LUA_CONTENT_PACK_DIR", config.lua.content_pack_dir);
        override_env!("MINING_PROGRESS_AGGREGATION_SECS", config.mining.progress_aggregation_secs);
        override_env!("MINING_PROGRESS_BATCH_ROWS", config.mining.progress_batch_rows);
        override_env!("COMBAT_PROGRESS_KEY_CAPACITY", config.combat.progress_key_capacity);
        override_env!("COMBAT_PROGRESS_PENDING_BATCHES", config.combat.progress_pending_batches);
        override_env!("COMBAT_NPC_WRECK_ID_BLOCK_SIZE", config.combat.npc_wreck_id_block_size);
        override_env!("COMBAT_NPC_WRECK_ID_RETRY_MS", config.combat.npc_wreck_id_retry_ms);
        override_env!("DAILY_GOALS_ENABLED", config.game.daily_goals.enabled);
        override_env!("DAILY_GOALS_PAYMENTS_ENABLED", config.game.daily_goals.payments_enabled);
        override_env!("DAILY_GOALS_HISTORY_PAGE_MAXIMUM", config.game.daily_goals.history_page_maximum);
        override_env!("DAILY_GOALS_ROLLOVER_BATCH_SIZE", config.game.daily_goals.rollover_batch_size);
        if let Some(value) = env("DAILY_GOALS_QA_ACCOUNT_IDS") {
            config.game.daily_goals.qa_account_ids = if value.trim().is_empty() {
                Vec::new()
            } else {
                value.split(',').map(|part| part.trim().parse::<i64>()
                    .map_err(|_| anyhow::anyhow!("invalid DAILY_GOALS_QA_ACCOUNT_IDS: {:?}", value)))
                    .collect::<Result<Vec<_>>>()?
            };
        }
        secret_env!("DATABASE_URL", config.database.url);
        secret_env!("DATABASE_PASSWORD", config.database.password);
        config.validate(progress_log_size)?;
        Ok(config)
    }

    pub fn validate(&self, progress_log_size: usize) -> Result<()> {
        self.server.validate()?;
        self.database.validate()?;
        self.development.validate()?;
        self.logging.validate()?;
        self.telemetry.validate()?;
        self.chat.validate()?;
        self.images.validate()?;
        self.gateway.validate()?;
        self.cdn.validate()?;
        self.scheduler.validate()?;
        self.lua.validate()?;
        self.game_config().validate(progress_log_size)?;
        Ok(())
    }

    pub fn source(&self) -> &str { &self.source }

    pub fn game_config(&self) -> GameConfig {
        GameConfig {
            bounty: self.bounty.clone(),
            map: self.map.clone(),
            shared_settings: self.shared_settings.clone(),
            daily_goals: self.game.daily_goals.clone(),
            projects: self.game.projects.clone(),
            fitting: self.game.fitting.clone(),
            safe_logoff: self.game.safe_logoff.clone(),
            accounts: self.accounts.clone(),
            characters: self.characters.clone(),
            market: self.market.clone(),
            trade: self.trade.clone(),
            store: self.store.clone(),
            repair: self.repair.clone(),
            repairable_ship: self.repairable_ship.clone(),
            missions: self.missions.clone(),
            standings: self.standings.clone(),
            combat: self.combat.clone(),
            npc: self.npc.clone(),
            crimewatch: self.crimewatch.clone(),
            mining: self.mining.clone(),
            salvage: self.salvage.clone(),
            exploration: self.exploration.clone(),
            industry: self.industry.clone(),
            progress: self.progress.clone(),
            fleets: self.fleets.clone(),
            corporations: self.corporations.clone(),
            contracts: self.contracts.clone(),
            clones: self.clones.clone(),
            mail: self.mail.clone(),
            calendar: self.calendar.clone(),
            space: self.space.clone(),
            expert_systems: self.expert_systems.clone(),
            gm: self.gm.clone(),
        }
    }

    pub fn cdn_url(&self) -> String { format!("http://{}", self.server.public_host) }

    /// machoNet global configuration handed to the client at handshake.
    pub fn global_config(&self) -> marshal::Value {
        marshal::Value::dict([
            ("imageserverurl", marshal::Value::str(format!("http://{}:{}/", self.server.public_host, self.images.port))),
            ("banned_words_enabled", marshal::Value::str(if self.chat.banned_words { "1" } else { "0" })),
            ("expert_system_feature_enabled", marshal::Value::str(if self.expert_systems.enabled { "1" } else { "0" })),
            ("character_rename_enabled", marshal::Value::str(if self.characters.rename_enabled { "1" } else { "0" })),
            ("ld-daily-goals-enabled-feature-flag", marshal::Value::str(if self.game.daily_goals.enabled { "1" } else { "0" })),
            ("ld-daily-goal-payment-enabled-feature-flag", marshal::Value::str(if self.game.daily_goals.enabled && self.game.daily_goals.payments_enabled { "1" } else { "0" })),
            ("ld-global_plex_market_experiment_enabled", marshal::Value::str("1")),
            ("soul_bound_system_unbind_enabled", marshal::Value::str("1")),
            ("world_task_enabled", marshal::Value::str("0")),
        ])
    }
}

static GAME: OnceLock<GameConfig> = OnceLock::new();

pub fn init_game(config: GameConfig) -> Result<&'static GameConfig> {
    if GAME.set(config).is_err() { bail!("game configuration was already initialized"); }
    Ok(game())
}

pub fn game() -> &'static GameConfig {
    GAME.get().expect("game configuration must be initialized before use")
}

#[cfg(test)]
mod tests;
