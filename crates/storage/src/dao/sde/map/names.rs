//! Startup map naming projections for `eveCfg.py`'s local-row formatters.
//! Reads native map objects, localization labels/text, NPC corporations, station
//! operations and type names once. It never queries game state or invents text.
use crate::Executor;
use infinity_sde::rows::map::{LocationLabel, LocationName, LocationNaming};
use tokio_postgres::Row;

fn from_row(row: &Row) -> LocationNaming {
    LocationNaming {
        item_id: row.get("item_id"), system_id: row.get("system_id"), group_id: row.get("group_id"),
        celestial_index: row.get("celestial_index"), orbit_index: row.get("orbit_index"), orbit_id: row.get("orbit_id"),
        station: row.get("station"), use_operation_name: row.get("use_operation_name"), destination_system: row.get("destination_system"),
        explicit_name: [row.get("name_en"), row.get("name_zh")], type_name: [row.get("type_en"), row.get("type_zh")],
        corporation_name: [row.get("corporation_en"), row.get("corporation_zh")], operation_name: [row.get("operation_en"), row.get("operation_zh")],
    }
}

pub async fn rows(ex: &(impl Executor + ?Sized)) -> Result<Vec<LocationNaming>, crate::Error> {
    Ok(ex.query("WITH objects AS (
        SELECT (data->>'celestialID')::bigint AS item_id, data, false AS station FROM sde_native.mapobjects__celestials
        UNION ALL SELECT (data->>'stationID')::bigint AS item_id, data, true AS station FROM sde_native.mapobjects__npcstations
    ) SELECT o.item_id, (o.data->>'solarSystemID')::bigint AS system_id, (o.data->>'groupID')::int AS group_id,
        (o.data->>'celestialIndex')::bigint AS celestial_index, (o.data->>'orbitIndex')::bigint AS orbit_index,
        (o.data->>'orbitID')::bigint AS orbit_id, o.station,
        COALESCE((o.data->>'useOperationName')::int <> 0, false) AS use_operation_name,
        CASE WHEN o.data->>'groupID' = $1 THEN (o.data->>'celestialNameID')::bigint END AS destination_system,
        CASE WHEN o.data->>'groupID' <> $1 THEN ne.data->>'text' END AS name_en,
        CASE WHEN o.data->>'groupID' <> $1 THEN nz.data->>'text' END AS name_zh,
        te.data->>'text' AS type_en, tz.data->>'text' AS type_zh,
        ce.data->>'text' AS corporation_en, cz.data->>'text' AS corporation_zh,
        oe.data->>'text' AS operation_en, oz.data->>'text' AS operation_zh
        FROM objects o
        LEFT JOIN sde_native.localization_fsd_en_us ne ON ne.key = o.data->>'celestialNameID'
        LEFT JOIN sde_native.localization_fsd_zh nz ON nz.key = o.data->>'celestialNameID'
        LEFT JOIN sde_native.types t ON t.key = o.data->>'typeID'
        LEFT JOIN sde_native.localization_fsd_en_us te ON te.key = t.data->>'typeNameID'
        LEFT JOIN sde_native.localization_fsd_zh tz ON tz.key = t.data->>'typeNameID'
        LEFT JOIN sde_native.npccorporations c ON c.key = o.data->>'ownerID'
        LEFT JOIN sde_native.localization_fsd_en_us ce ON ce.key = c.data->>'nameID'
        LEFT JOIN sde_native.localization_fsd_zh cz ON cz.key = c.data->>'nameID'
        LEFT JOIN sde_native.stationoperations op ON op.key = o.data->>'operationID'
        LEFT JOIN sde_native.localization_fsd_en_us oe ON oe.key = op.data->>'operationNameID'
        LEFT JOIN sde_native.localization_fsd_zh oz ON oz.key = op.data->>'operationNameID'
        ORDER BY o.item_id, o.station", &[&infinity_core::consts::GROUP_STARGATE.to_string()]).await?.iter().map(from_row).collect())
}

fn label_from_row(row: &Row) -> LocationLabel {
    LocationLabel { label: row.get("label"), text: [row.get("english"), row.get("chinese")] }
}

pub async fn labels(ex: &(impl Executor + ?Sized)) -> Result<Vec<LocationLabel>, crate::Error> {
    Ok(ex.query("SELECT l.value->>'label' AS label, en.data->>'text' AS english, zh.data->>'text' AS chinese
        FROM sde_native.localization_fsd_main m CROSS JOIN LATERAL jsonb_each(m.data->'text') l
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = l.value->>'messageID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = l.value->>'messageID'
        WHERE m.key = 'labels' AND l.value->>'FullPath' = 'UI/Locations'
        ORDER BY l.key", &[]).await?.iter().map(label_from_row).collect())
}

fn agent_from_row(row: &Row) -> LocationName {
    LocationName { item_id: row.get("item_id"), text: [row.get("english"), row.get("chinese")] }
}

/// NPC owner aliases, including ordinary characters as well as agents.
/// Deletion is filtered at startup; service consumers apply agent eligibility.
pub async fn agents(ex: &(impl Executor + ?Sized)) -> Result<Vec<LocationName>, crate::Error> {
    Ok(ex.query("SELECT n.key::bigint AS item_id, COALESCE(en.data->>'text', r.data->'name'->>'en') AS english, COALESCE(zh.data->>'text', r.data->'name'->>'zh') AS chinese
        FROM sde_native.npccharacters n
        LEFT JOIN sde.npc_characters r ON r.character_id::text = n.key
        LEFT JOIN sde_native.localization_fsd_en_us en ON en.key = n.data->>'nameID'
        LEFT JOIN sde_native.localization_fsd_zh zh ON zh.key = n.data->>'nameID'
        WHERE NOT COALESCE((n.data->>'deleted')::boolean, false)
        ORDER BY n.key", &[]).await?.iter().map(agent_from_row).collect())
}
