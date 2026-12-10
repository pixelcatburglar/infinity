//! Startup projection of referenced native localization text.
//! This server-startup DAO has no direct client mirror.
//! Sources: `sde_native.localization_fsd_en_us`, `localization_fsd_zh`, `dungeons`, `archetypes`, `types`, `marketgroups` and `contributionmethods`.
//! Set-based contribution-ID membership avoids correlated per-localization-row scans.
//! Other languages and unreferenced localization entries are unsupported.

use crate::Executor;
use crate::Error;
use infinity_sde::localization::{LocalizedText, LocalizationLabel};

fn from_row(row: &tokio_postgres::Row) -> LocalizedText {
    LocalizedText { id: row.get("id"), text: row.get("text") }
}

/// Current client activity-template name/description message pairs; the actual
/// text remains in native localization, never embedded in authored content.
const MERCENARY_ACTIVITY_MESSAGES: [i64; 8] = [872442, 872443, 872444, 872445, 872446, 872447, 872448, 872449];

pub async fn english(ex: &(impl Executor + ?Sized)) -> Result<Vec<LocalizedText>, Error> {
    Ok(ex.query("SELECT l.key::bigint AS id, l.data->>'text' AS text FROM sde_native.localization_fsd_en_us l WHERE l.key::bigint = ANY($1) OR EXISTS (SELECT 1 FROM sde_native.dungeons d WHERE d.data->>'dungeonNameID' = l.key) OR l.key IN (SELECT c.data->>'titleID' FROM sde_native.contributionmethods c UNION ALL SELECT c.data->>'descriptionID' FROM sde_native.contributionmethods c) ORDER BY l.key::bigint", &[&MERCENARY_ACTIVITY_MESSAGES.as_slice()]).await?.iter().map(from_row).collect())
}

pub async fn chinese(ex: &(impl Executor + ?Sized)) -> Result<Vec<LocalizedText>, Error> {
    Ok(ex.query("SELECT l.key::bigint AS id, l.data->>'text' AS text FROM sde_native.localization_fsd_zh l WHERE l.key::bigint = ANY($1) OR EXISTS (SELECT 1 FROM sde_native.dungeons d WHERE d.data->>'dungeonNameID' = l.key) OR l.key IN (SELECT a.data->>'titleID' FROM sde_native.archetypes a WHERE a.key IN (SELECT d.data->>'archetypeID' FROM sde_native.dungeons d)) OR EXISTS (SELECT 1 FROM sde_native.types t WHERE t.data->>'typeNameID' = l.key) OR EXISTS (SELECT 1 FROM sde_native.marketgroups m WHERE m.data->>'nameID' = l.key) OR l.key IN (SELECT c.data->>'titleID' FROM sde_native.contributionmethods c UNION ALL SELECT c.data->>'descriptionID' FROM sde_native.contributionmethods c) ORDER BY l.key::bigint", &[&MERCENARY_ACTIVITY_MESSAGES.as_slice()]).await?.iter().map(from_row).collect())
}

/// Native parameter and UI labels, read once alongside localization text.
pub async fn labels(ex: &(impl Executor + ?Sized)) -> Result<Vec<LocalizationLabel>, Error> {
    Ok(ex.query("SELECT (l.value->>'FullPath') || '/' || (l.value->>'label') AS label,
        (l.value->>'messageID')::bigint AS message_id
        FROM sde_native.localization_fsd_main m
        CROSS JOIN LATERAL jsonb_each(m.data->'text') l
        WHERE m.key = 'labels' AND (l.value->>'FullPath' LIKE 'UI/GameGoalConfig/%' OR l.value->>'FullPath' IN ('UI/Common', 'UI/Corporations/Goals'))
        ORDER BY label", &[]).await?.iter().map(label_from_row).collect())
}

fn label_from_row(row: &tokio_postgres::Row) -> LocalizationLabel {
    LocalizationLabel { label: row.get("label"), message_id: row.get("message_id") }
}

fn name_from_row(row: &tokio_postgres::Row) -> infinity_sde::rows::map::LocationName {
    infinity_sde::rows::map::LocationName {
        item_id: row.get("item_id"), text: [row.get("english"), row.get("chinese")],
    }
}

/// Literal inventory aliases, loaded once rather than fetched by search RPCs.
pub async fn type_names(ex: &(impl Executor + ?Sized)) -> Result<Vec<infinity_sde::rows::map::LocationName>, Error> {
    Ok(ex.query("SELECT t.type_id::bigint AS item_id,
        COALESCE(en.data->>'text', t.name) AS english,
        COALESCE(zh.data->>'text', t.data->'name'->>'zh') AS chinese
        FROM sde.inv_types t LEFT JOIN sde_native.types n ON n.key = t.type_id::text
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = n.data->>'typeNameID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = n.data->>'typeNameID'
        ORDER BY t.type_id", &[]).await?.iter().map(name_from_row).collect())
}

pub async fn corporation_names(ex: &(impl Executor + ?Sized)) -> Result<Vec<infinity_sde::rows::map::LocationName>, Error> {
    Ok(ex.query("SELECT c.corporation_id::bigint AS item_id,
        COALESCE(en.data->>'text', c.name) AS english,
        COALESCE(zh.data->>'text', c.data->'name'->>'zh') AS chinese
        FROM sde.crp_npc_corporations c LEFT JOIN sde_native.npccorporations n ON n.key = c.corporation_id::text
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = n.data->>'nameID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = n.data->>'nameID'
        ORDER BY c.corporation_id", &[]).await?.iter().map(name_from_row).collect())
}

pub async fn faction_names(ex: &(impl Executor + ?Sized)) -> Result<Vec<infinity_sde::rows::map::LocationName>, Error> {
    Ok(ex.query("SELECT f.faction_id::bigint AS item_id,
        COALESCE(en.data->>'text', f.name) AS english,
        COALESCE(zh.data->>'text', f.data->'name'->>'zh') AS chinese
        FROM sde.chr_factions f LEFT JOIN sde_native.factions n ON n.key = f.faction_id::text
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = n.data->>'nameID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = n.data->>'nameID'
        ORDER BY f.faction_id", &[]).await?.iter().map(name_from_row).collect())
}

/// Native map divisions carry localization message IDs; typed names are fallbacks.
pub async fn map_names(ex: &(impl Executor + ?Sized)) -> Result<Vec<infinity_sde::rows::map::LocationName>, Error> {
    Ok(ex.query("SELECT r.region_id::bigint AS item_id,
        COALESCE(en.data->>'text', r.name) AS english,
        COALESCE(zh.data->>'text', r.data->'name'->>'zh') AS chinese
        FROM sde.map_regions r LEFT JOIN sde_native.regions n ON n.key = r.region_id::text
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = n.data->>'nameID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = n.data->>'nameID'
        UNION ALL SELECT c.constellation_id::bigint AS item_id,
        COALESCE(en.data->>'text', c.name) AS english,
        COALESCE(zh.data->>'text', c.data->'name'->>'zh') AS chinese
        FROM sde.map_constellations c LEFT JOIN sde_native.constellations n ON n.key = c.constellation_id::text
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = n.data->>'nameID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = n.data->>'nameID'
        UNION ALL SELECT solar_system_id::bigint AS item_id, name AS english, data->'name'->>'zh' AS chinese FROM sde.map_solar_systems
        ORDER BY item_id", &[]).await?.iter().map(name_from_row).collect())
}
