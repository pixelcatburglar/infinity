//! Absolute module-condition writes captured from the owning ship actor.
//! Identity guards cover the fitted singleton, its owner, slot and type. The
//! caller holds the existing hull/snapshot locks and owns transaction policy.
use crate::Executor;
use crate::Error;

#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub ship: i64,
    pub owner: i64,
    pub module: i64,
    pub type_id: i32,
    pub flag: i32,
    pub damage: f64,
    pub offline: bool,
}

pub async fn save(ex: &(impl Executor + ?Sized), rows: &[Write]) -> Result<Vec<i64>, Error> {
    if rows.is_empty() { return Ok(Vec::new()); }
    let ships: Vec<_> = rows.iter().map(|row| row.ship).collect();
    let owners: Vec<_> = rows.iter().map(|row| row.owner).collect();
    let modules: Vec<_> = rows.iter().map(|row| row.module).collect();
    let types: Vec<_> = rows.iter().map(|row| row.type_id).collect();
    let flags: Vec<_> = rows.iter().map(|row| row.flag).collect();
    let damage: Vec<_> = rows.iter().map(|row| row.damage).collect();
    let offline: Vec<_> = rows.iter().map(|row| row.offline).collect();
    Ok(ex.query(
        "WITH input AS (SELECT * FROM unnest($1::bigint[], $2::bigint[], $3::bigint[], $4::integer[], $5::integer[], $6::float8[], $7::boolean[]) AS r(ship, owner, module, type_id, flag, damage, offline)), \
         target AS (SELECT i.item_id, r.damage, r.offline FROM game.items i JOIN input r ON i.item_id = r.module \
             WHERE i.location_id = r.ship AND i.owner_id = r.owner AND i.type_id = r.type_id AND i.flag_id = r.flag AND i.singleton AND i.jump_clone_id IS NULL \
             AND EXISTS (SELECT 1 FROM game.items h WHERE h.item_id = r.ship AND h.owner_id = r.owner AND h.singleton AND h.jump_clone_id IS NULL) ORDER BY i.item_id FOR UPDATE OF i), \
         offlined AS (UPDATE game.items i SET online = false FROM target t WHERE i.item_id = t.item_id AND t.offline RETURNING i.item_id) \
         INSERT INTO game.item_attributes (item_id, attribute_id, value, cargo_unlimited) \
             SELECT item_id, $8, damage, false FROM target ORDER BY item_id \
             ON CONFLICT (item_id, attribute_id) DO UPDATE SET value = EXCLUDED.value, cargo_unlimited = false RETURNING item_id",
        &[&ships, &owners, &modules, &types, &flags, &damage, &offline, &infinity_core::consts::dogma::ATTR_HULL_DAMAGE],
    ).await?.iter().map(|row| row.get("item_id")).collect())
}
