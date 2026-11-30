//! Async startup orchestration and server policy adapters for `infinity_sde` datasets.
//! The loader has no direct client mirror; consumers include `dogma/effects/modifiers.py:8-140`,
//! `dogma/const.py:7-51`, `eve/common/script/dogma/baseDogmaLocation.py:1960-1967`,
//! `eve/client/script/remote/michelle.py:491-532` and
//! `eve/client/script/parklife/autopilot.py:260-261,329-332`.
//! Sources are typed SDE, including races, bloodlines and NPC characters, and selected native
//! projections, including compression mappings, type lists, graphic locations and dynamic item definitions, via `dao::sde`; immutable models and canonical DTOs belong to `infinity_sde`.
//! Expert-system definitions are loaded from `sde_native.expertsystems` and validated
//! against typed inventory categories; lifecycle state and acquisition are not handled here.
//! Sovereignty Hub component definitions and crimewatch `enforceCriminalFlag`
//! components come from `sde_native.spacecomponentsbytype`;
//! campaign and command-node definitions are not loaded.
//! Achievement definitions are verified once from the retail CDN source; progress is not modeled here.
//! Server-authored rookie fits are validated against race and inventory data at startup.
//! Repairable-ship recovery configuration comes from `sde_native.repairabletypesconfig`,
//! `sde_native.typerefurbishedcomponentconfig` and `sde_native.unrepairableitemsconfig`;
//! randomized reprocessing drops are detected but not modelled.
//! Command-burst modifier collections come from `sde_native.dbuffcollections`;
//! their runtime application and expiry are not handled here.
//! Celestial collision radii are resolved here for the wire and placement callers.
//! Tactical ship stance hull/mode mappings mirror client `shipmode/data.py` and are
//! validated against the loaded types and dogma at startup.
//! Typed dogma_effect_modifiers and build_info are intentionally unused: modifiers come from dogma_effects instead.
//! Native blueprints and stationoperations are unused under the typed-table ruling.
//! The operator-imported LP store offer catalogue comes from `game.lp_offers` and is read once here.
//! The admitted positional superweapon catalogue is the server's own embedded
//! `content/super_weapons.json`; refused superweapon types have no row.
pub(crate) mod characters;
pub(crate) mod compression;
pub(crate) mod corporations;
pub(crate) mod corporation_roles;
pub(crate) mod contribution_methods;
pub(crate) mod crates;
pub(crate) mod dbuff;
pub(crate) mod dogma;
pub(crate) mod dungeons;
pub(crate) mod expert_systems;
pub(crate) mod accounting;
pub(crate) mod factions;
pub(crate) mod graphic_locations;
pub(crate) mod industry;
pub(crate) mod localization;
pub(crate) mod lp_offers;
pub(crate) mod map;
pub(crate) mod missions;
pub(crate) mod prices;
pub(crate) mod rookie_fits;
pub(crate) mod repairable_ship;
pub(crate) mod ship_skins;
pub(crate) mod ship_stances;
pub(crate) mod space_components;
pub(crate) mod skill_plans;
pub(crate) mod sovereignty;
pub(crate) mod crimewatch;
pub(crate) mod store;
pub(crate) mod super_weapons;
pub(crate) mod types;
pub(crate) mod typelists;
pub(crate) mod wrecks;

use crate::db::Db;
use std::{sync::Arc, time::Instant};

use infinity_sde::Sde;

pub async fn load(db: &Db) -> anyhow::Result<Sde> {
        let started = Instant::now();
        let achievements = infinity_content::achievements::Achievements::load(infinity_content::retail::cdn("achievements").ok_or_else(|| anyhow::anyhow!("missing achievements content"))?)
            .map_err(|error| error.context("loading achievement catalogue"))?;
        let (mut types, dogma, map, factions, npc_corporations, corporation_roles, localization, wrecks, industry, ship_skins, missions, mut dungeons, characters, graphic_locations, dynamic_rows, prices, lp_offers) = tokio::try_join!(
            types::load(db), dogma::load(db), map::load(db),
            factions::load(db), corporations::load(db), corporation_roles::load(db), localization::load(db), wrecks::load(db),
            async { industry::load(db).await.map_err(anyhow::Error::from) },
            async { ship_skins::load(db).await.map_err(anyhow::Error::from) },
            missions::load(db), dungeons::load(db),
            characters::load(db),
            graphic_locations::load(db),
            async { infinity_storage::dao::sde::dynamic_items::load(db).await.map_err(anyhow::Error::from) },
            prices::load(db),
            lp_offers::load(db),
        )?;
        let rookie_fits = Arc::new(rookie_fits::load(&types, &characters)?);
        let super_weapons = super_weapons::load(&types)?;
        let (compression, typelists, crates, (expert_systems, store), accounting, skill_plans, sovereignty, crimewatch, space_components, contribution_methods, mut dbuffs) = tokio::try_join!(
            compression::load(db, &types),
            typelists::load(db, &types),
            crates::load(db, &types),
            async {
                let experts = expert_systems::load(db, &types).await?;
                let store = store::load(db, &types, &experts).await?;
                Ok::<_, anyhow::Error>((experts, store))
            },
            accounting::load(db),
            skill_plans::load(db, &types),
            sovereignty::load(db, &types),
            crimewatch::load(db, &types),
            space_components::load(db, &types),
            contribution_methods::load(db),
            dbuff::load(db),
        )?;
        let repairable_ship = repairable_ship::load(db, &types, &industry, &compression).await?;
        let dynamic_items = infinity_sde::dynamic_items::DynamicItems::from_rows(dynamic_rows, &types, &dogma);
        wrecks.validate_ships(&types)?;
        types.index_modifiers(&dogma);
        dbuffs.bind_server_policy(&types, &dogma)?;
        ship_stances::validate(&types, &dogma)?;
        dungeons.index_map(&map);
        tracing::info!(target: "infinity_server::sde", types = types.len(), dogma_attributes = dogma.attribute_count(), dogma_effects = dogma.effect_count(), systems = map.systems().count(), stations = map.stations().count(), celestials = map.all_celestials().count(), factions = factions.len(), npc_corporations = npc_corporations.len(), localization = localization.len(), expert_systems = expert_systems.iter().count(), accounting_entries = accounting.iter().count(), elapsed_ms = started.elapsed().as_millis(), "SDE loaded");
        Ok(Sde { achievements, contribution_methods, types, crates, compression, sovereignty, crimewatch, space_components, dogma, dbuffs, dynamic_items, expert_systems, skill_plans, accounting, map, graphic_locations, factions, npc_corporations, corporation_roles, localization, wrecks, industry, store, ship_skins, missions, dungeons, characters, rookie_fits, typelists, prices, lp_offers, repairable_ship, super_weapons })
    }

