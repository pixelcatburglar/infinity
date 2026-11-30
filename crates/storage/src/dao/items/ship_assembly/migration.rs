//! One-time startup cutover of `game.items.ship_assembly_id` and its marker.
//! It classifies real ships through `sde.inv_types` (category `CATEGORY_SHIP`),
//! refuses malformed or unclassifiable candidates instead of guessing, leaves
//! packaged items, nonships and recovery escrow authority NULL, and assigns a
//! fresh lifetime serial to every other existing assembled hull.
//! `migrate` runs once while `schema_on_start` is set; with the marker present
//! it validates live/dead invariants and never repopulates arbitrary NULLs.
//! `validate` is the `schema_on_start = false` shape check and performs no
//! full inventory audit. Both run on the caller's startup transaction; neither
//! opens a connection, notifies a client or touches `World`.
use infinity_core::consts::{CATEGORY_SHIP, NPC_CORP_INTERBUS};
use crate::Executor;

fn refuse(message: &str) -> crate::Error {
    crate::Error::Progress(anyhow::anyhow!(message.to_string()))
}

async fn marker(ex: &(impl Executor + ?Sized)) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT singleton FROM game.ship_assembly_cutover_complete LIMIT 1", &[]).await?.is_some())
}

async fn column_present(ex: &(impl Executor + ?Sized)) -> Result<bool, crate::Error> {
    Ok(ex.query_one(
        "SELECT (SELECT count(*) FROM information_schema.columns WHERE table_schema='game' AND \
         ((table_name='items' AND column_name='ship_assembly_id') OR \
          (table_name='repairable_recovery_groups' AND column_name='source_ship_assembly_id'))) = 2 AS present",
        &[],
    ).await?.get("present"))
}

/// Validate classification and recorded escrow shape on both cutover and replay.
async fn validate_shapes(ex: &(impl Executor + ?Sized)) -> Result<bool, crate::Error> {
    let active = crate::dao::repairable_ship::Status::ACTIVE.map(|status| status as i16);
    let bad_custody: bool = ex.query_one(
        "SELECT EXISTS (SELECT 1 FROM game.repairable_recovery_items m \
         LEFT JOIN game.repairable_recovery_groups g ON g.group_id=m.group_id \
         LEFT JOIN game.items i ON i.item_id=m.item_id \
         WHERE (m.status = ANY($1::smallint[]) AND (g.group_id IS NULL OR i.item_id IS NULL \
           OR i.owner_id <> $2 OR i.location_id <> m.group_id OR i.type_id <> m.type_id \
           OR i.flag_id <> m.flag_id OR i.singleton <> m.singleton OR i.quantity <> m.quantity \
           OR i.ship_assembly_id IS NOT NULL OR i.jump_clone_id IS NOT NULL OR i.brain_slot IS NOT NULL \
           OR i.brain_activated_at IS NOT NULL OR i.brain_expires_at IS NOT NULL OR i.brain_effect_ids IS NOT NULL \
           OR (i.item_id=g.source_item_id AND (m.original_owner_id <> g.source_owner_id \
             OR i.type_id <> g.source_type_id OR i.flag_id <> g.source_flag_id \
             OR i.quantity <> g.source_quantity OR i.singleton <> g.source_singleton \
             OR g.source_brain_slot IS NOT NULL OR g.source_jump_clone_id IS NOT NULL \
             OR i.x IS DISTINCT FROM g.source_x OR i.y IS DISTINCT FROM g.source_y OR i.z IS DISTINCT FROM g.source_z)))) \
         OR (NOT (m.status = ANY($1::smallint[])) AND i.item_id IS NOT NULL)) AS bad",
        &[&&active[..], &NPC_CORP_INTERBUS],
    ).await?.get("bad");
    if bad_custody { return Err(refuse("inconsistent recovery custody")); }
    let has_items: bool = ex.query_one("SELECT EXISTS (SELECT 1 FROM game.items) AS present", &[]).await?.get("present");
    if !has_items { return Ok(false); }
    let classified: bool = ex.query_one("SELECT EXISTS (SELECT 1 FROM sde.inv_types) AS present", &[]).await?.get("present");
    if !classified { return Err(refuse("cannot classify items because sde.inv_types is empty")); }
    let unknown: bool = ex.query_one(
        "SELECT EXISTS (SELECT 1 FROM game.items i LEFT JOIN sde.inv_types t ON t.type_id=i.type_id \
         WHERE (i.singleton OR i.ship_assembly_id IS NOT NULL) AND (t.type_id IS NULL OR t.category_id IS NULL)) AS bad", &[],
    ).await?.get("bad");
    if unknown { return Err(refuse("physical item lacks static type or category classification")); }
    let malformed: bool = ex.query_one(
        "SELECT EXISTS (SELECT 1 FROM game.items i JOIN sde.inv_types t ON t.type_id=i.type_id \
         WHERE (t.category_id=$1 AND ((i.singleton AND i.quantity<>1) OR i.jump_clone_id IS NOT NULL \
           OR i.brain_slot IS NOT NULL OR i.brain_activated_at IS NOT NULL \
           OR i.brain_expires_at IS NOT NULL OR i.brain_effect_ids IS NOT NULL)) \
           OR (i.ship_assembly_id IS NOT NULL AND (t.category_id<>$1 OR NOT i.singleton OR i.quantity<>1 \
             OR i.ship_assembly_id<=0))) AS bad", &[&CATEGORY_SHIP],
    ).await?.get("bad");
    if malformed { return Err(refuse("malformed ship or invalid assembly authority")); }
    Ok(true)
}

/// Apply the offline cutover, or validate it when already applied.
pub async fn migrate(ex: &(impl Executor + ?Sized)) -> Result<(), crate::Error> {
    let complete = marker(ex).await?;
    let has_items = validate_shapes(ex).await?;
    if has_items {
        let active = crate::dao::repairable_ship::Status::ACTIVE.map(|status| status as i16);
        if !complete {
            ex.execute(
                "UPDATE game.items i SET ship_assembly_id=nextval('game.ship_assembly_id_seq') \
                 FROM sde.inv_types t WHERE t.type_id=i.type_id AND t.category_id=$1 \
                 AND i.singleton AND i.quantity=1 AND i.ship_assembly_id IS NULL \
                 AND NOT EXISTS (SELECT 1 FROM game.repairable_recovery_items m \
                   WHERE m.item_id=i.item_id AND m.status=ANY($2::smallint[]))",
                &[&CATEGORY_SHIP, &&active[..]],
            ).await?;
        }
        let missing: bool = ex.query_one(
            "SELECT EXISTS (SELECT 1 FROM game.items i JOIN sde.inv_types t ON t.type_id=i.type_id \
             WHERE t.category_id=$1 AND i.singleton AND i.ship_assembly_id IS NULL \
             AND NOT EXISTS (SELECT 1 FROM game.repairable_recovery_items m \
               WHERE m.item_id=i.item_id AND m.status=ANY($2::smallint[]))) AS bad",
            &[&CATEGORY_SHIP, &&active[..]],
        ).await?.get("bad");
        if missing { return Err(refuse("a live assembled hull has no assembly serial")); }
        if !complete { validate_shapes(ex).await?; }
    }
    if !complete { insert_marker(ex).await?; }
    Ok(())
}

/// Shape-only validation for `schema_on_start = false`; it establishes that the
/// cutover completed and the storage exists, without scanning the inventory.
pub async fn validate(ex: &(impl Executor + ?Sized)) -> Result<(), crate::Error> {
    if !column_present(ex).await? {
        return Err(refuse("ship assembly column is missing; start with schema_on_start to cut over"));
    }
    if ex.query_opt("SELECT to_regclass('game.ship_assembly_id_seq') IS NOT NULL AS present", &[]).await?
        .is_none_or(|row| !row.get::<_, bool>("present"))
    {
        return Err(refuse("ship assembly sequence is missing; start with schema_on_start to cut over"));
    }
    if !marker(ex).await? {
        return Err(refuse("ship assembly cutover is incomplete; start with schema_on_start to migrate"));
    }
    Ok(())
}

async fn insert_marker(ex: &(impl Executor + ?Sized)) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.ship_assembly_cutover_complete (singleton) VALUES (true) ON CONFLICT DO NOTHING", &[]).await?;
    Ok(())
}
