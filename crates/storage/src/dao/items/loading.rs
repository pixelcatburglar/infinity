//! Inventory item row loading from `game.items`.
//! Quantity-ordered queries use quantity and item ID; other queries use item ID.
//! Dormant clone implants are excluded from all ordinary item queries.
//! Sparse instance binding identity is projected in the same inventory statement.
//! This DAO has no direct client mirror or wire contract; owning services supply those.
//! Transactions, refusals, notifications and World are caller concerns.

use crate::Executor;
use super::pending_reloads::PendingReload;
use tokio_postgres::Row;

#[derive(Clone, Debug)]
pub struct Item {
    pub item_id: i64,
    pub type_id: i32,
    pub owner_id: i64,
    pub location_id: i64,
    pub flag_id: i32,
    pub quantity: i64,
    pub singleton: bool,
    pub group_id: i64,
    pub category_id: i64,
    pub custom_info: Option<String>,
    pub binding_owner: Option<i64>,
}

pub struct GameItem {
    pub item_id: i64, pub type_id: i32, pub owner_id: i64, pub location_id: i64,
    pub flag_id: i32, pub quantity: i64, pub singleton: bool, pub custom_info: Option<String>,
    pub binding_owner: Option<i64>,
}

impl GameItem {
    pub(super) fn from_row(r: &Row) -> Self {
        Self {
            item_id: r.get("item_id"), type_id: r.get("type_id"), owner_id: r.get("owner_id"),
            location_id: r.get("location_id"), flag_id: r.get("flag_id"), quantity: r.get("quantity"),
            singleton: r.get("singleton"), custom_info: r.get("custom_info"),
            binding_owner: r.get("binding_owner"),
        }
    }
}

pub struct CapacitySnapshot {
    pub parent: Option<GameItem>,
    pub items: Vec<GameItem>,
    pub reloads: Vec<PendingReload>,
}

/// Reads the parent, active direct children and source reservations in one snapshot.
pub async fn capacity_snapshot(ex: &(impl Executor + ?Sized), id: i64) -> Result<CapacitySnapshot, crate::Error> {
    let rows = ex.query(
        "SELECT 'parent'::text AS kind, i.item_id, i.type_id, i.owner_id, i.location_id,
                i.flag_id, i.quantity::bigint AS quantity, i.singleton, i.custom_info,
                NULL::bigint AS reload_id, NULL::bigint AS ship_id, NULL::bigint AS module_id,
                NULL::integer AS source_flag, NULL::bigint AS source_location_id,
                (SELECT bound_owner_id FROM game.item_soul_bindings b WHERE b.item_id = i.item_id) AS binding_owner
         FROM game.items i WHERE i.item_id = $1 AND i.jump_clone_id IS NULL
         UNION ALL
         SELECT 'item'::text, i.item_id, i.type_id, i.owner_id, i.location_id,
                i.flag_id, i.quantity::bigint, i.singleton, i.custom_info,
                NULL::bigint, NULL::bigint, NULL::bigint, NULL::integer, NULL::bigint,
                (SELECT bound_owner_id FROM game.item_soul_bindings b WHERE b.item_id = i.item_id)
         FROM game.items i WHERE i.location_id = $1 AND i.jump_clone_id IS NULL
         UNION ALL
         SELECT 'reload'::text, NULL::bigint, r.type_id, r.owner_id, NULL::bigint,
                r.flag_id, r.quantity::bigint, NULL::boolean, NULL::text,
                r.reload_id, r.ship_id, r.module_id, r.source_flag, r.source_location_id, r.binding_owner
         FROM game.pending_reloads r WHERE r.source_location_id = $1
         ORDER BY kind, item_id, reload_id",
        &[&id],
    ).await?;
    let mut snapshot = CapacitySnapshot { parent: None, items: Vec::new(), reloads: Vec::new() };
    for row in &rows {
        match row.get::<_, &str>("kind") {
            "parent" => snapshot.parent = Some(GameItem::from_row(row)),
            "item" => snapshot.items.push(GameItem::from_row(row)),
            "reload" => snapshot.reloads.push(PendingReload::from_row(row)),
            _ => unreachable!("capacity snapshot tag"),
        }
    }
    Ok(snapshot)
}

/// The existing item predicates, with parameters in their original SQL order.
pub enum ItemQuery<'a> {
    Id(i64), Ids(&'a [i64]), IdAt(i64, i64),
    IdsOwnerLocations(&'a [i64], i64, i64, i64),
    Location(i64), IdOrLocation(i64), LocationFlags(i64, &'a [i32]), LocationOwnerFlags(i64, i64, &'a [i32]),
    LocationOwner(i64, i64), Owner(i64), OwnerExceptSelf(i64), LocationExceptFlag(i64, i32),
    IdOrLocationExceptFlag(i64, i32), OwnerLocation(i64, i64), OwnerLocationFlag(i64, i64, i32),
    LocationFlagTypeOwnerStack(i64, i32, i32, i64),
    OwnerLocationFlagTypeDescending(i64, i64, i32, i32),
    OwnerLocationFlagTypeStackAscending(i64, i64, i32, i32),
    OwnerTypeTwoLocations(i64, i32, i64, i32, i64, i32),
}

pub async fn load_items(ex: &(impl Executor + ?Sized), query: ItemQuery<'_>) -> Result<Vec<GameItem>, crate::Error> {
    use ItemQuery::*;
    let filter = match &query {
        Id(..) => "i.item_id = $1",
        Ids(..) => "i.item_id = ANY($1)",
        IdAt(..) => "i.item_id = $1 AND i.location_id = $2",
        IdsOwnerLocations(..) => "i.item_id = ANY($1) AND i.owner_id = $2 AND (i.location_id = $3 OR i.location_id = $4)",
        Location(..) => "i.location_id = $1",
        IdOrLocation(..) => "i.item_id = $1 OR i.location_id = $1",
        LocationFlags(..) => "i.location_id = $1 AND i.flag_id = ANY($2)",
        LocationOwnerFlags(..) => "i.location_id = $1 AND i.owner_id = $2 AND i.flag_id = ANY($3)",
        LocationOwner(..) => "i.location_id = $1 AND i.owner_id = $2",
        Owner(..) => "i.owner_id = $1",
        OwnerExceptSelf(..) => "i.owner_id = $1 AND i.item_id <> $1",
        LocationExceptFlag(..) => "i.location_id = $1 AND i.flag_id <> $2",
        IdOrLocationExceptFlag(..) => "i.item_id = $1 OR (i.location_id = $1 AND i.flag_id <> $2)",
        OwnerLocation(..) => "i.owner_id = $1 AND i.location_id = $2",
        OwnerLocationFlag(..) => "i.owner_id = $1 AND i.location_id = $2 AND i.flag_id = $3",
        LocationFlagTypeOwnerStack(..) => "i.location_id = $1 AND i.flag_id = $2 AND i.type_id = $3 AND i.owner_id = $4 AND NOT i.singleton",
        OwnerLocationFlagTypeDescending(..) => "i.owner_id = $1 AND i.location_id = $2 AND i.flag_id = $3 AND i.type_id = $4",
        OwnerLocationFlagTypeStackAscending(..) => "i.owner_id = $1 AND i.location_id = $2 AND i.flag_id = $3 AND i.type_id = $4 AND NOT i.singleton",
        OwnerTypeTwoLocations(..) => "i.owner_id = $1 AND i.type_id = $2 AND ((i.location_id = $3 AND i.flag_id = $4) OR (i.location_id = $5 AND i.flag_id = $6))",
    };
    let order = match &query {
        OwnerLocationFlagTypeDescending(..) => "i.quantity DESC, i.item_id",
        OwnerLocationFlagTypeStackAscending(..) => "i.quantity, i.item_id",
        _ => "i.item_id",
    };
    let sql = format!("SELECT i.item_id, i.type_id, i.owner_id, i.location_id, i.flag_id, i.quantity, i.singleton,
                        i.custom_info, b.bound_owner_id AS binding_owner FROM game.items i LEFT JOIN game.item_soul_bindings b USING (item_id) WHERE ({filter}) AND i.jump_clone_id IS NULL ORDER BY {order}");
    let rows = match &query {
        Id(a) | Location(a) | IdOrLocation(a) | Owner(a) | OwnerExceptSelf(a) => ex.query(&sql, &[a]).await?,
        Ids(a) => ex.query(&sql, &[a]).await?,
        IdAt(a,b) | LocationOwner(a,b) | OwnerLocation(a,b) => ex.query(&sql, &[a,b]).await?,
        IdsOwnerLocations(a,b,c,d) => ex.query(&sql, &[a,b,c,d]).await?,
        LocationFlags(a,b) => ex.query(&sql, &[a,b]).await?,
        LocationOwnerFlags(a,b,c) => ex.query(&sql, &[a,b,c]).await?,
        LocationExceptFlag(a,b) | IdOrLocationExceptFlag(a,b) => ex.query(&sql, &[a,b]).await?,
        OwnerLocationFlag(a,b,c) => ex.query(&sql, &[a,b,c]).await?,
        LocationFlagTypeOwnerStack(a,b,c,d) => ex.query(&sql, &[a,b,c,d]).await?,
        OwnerLocationFlagTypeDescending(a,b,c,d) | OwnerLocationFlagTypeStackAscending(a,b,c,d) => ex.query(&sql, &[a,b,c,d]).await?,
        OwnerTypeTwoLocations(a,b,c,d,e,f) => ex.query(&sql, &[a,b,c,d,e,f]).await?,
    };
    Ok(rows.iter().map(GameItem::from_row).collect())
}
