//! Fighter attachments in the shared item loss tree.
//! A tube binding points at the squadron item, so the binding must be cleared
//! before that item is physically deleted. Member loss receipts have no item
//! foreign key on purpose: an irreversible business result outlives the item.

use crate::Executor;

/// Clears every tube binding whose squadron is in the destroyed item subset.
/// One set-based statement; the caller already owns the loss transaction.
pub async fn clear_tubes(ex: &(impl Executor + ?Sized), squadrons: &[i64]) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.fighter_tubes SET squadron_id=NULL, task=NULL, phase='EMPTY', started_at=NULL, deadline=NULL, revision=revision+1 WHERE squadron_id = ANY($1)", &[&squadrons]).await
}

/// External launched craft are outside the physical closure, but their item
/// locks join the loss lock union before any controller binding is changed.
pub async fn controlled_by(ex: &(impl Executor + ?Sized), ships: &[i64]) -> Result<Vec<i64>, crate::Error> {
    Ok(ex.query("SELECT item_id FROM game.fighter_squadrons WHERE controller_ship_id=ANY($1) ORDER BY item_id",
        &[&ships]).await?.iter().map(|row| row.get("item_id")).collect())
}

/// A destroyed controller is not a destroyed airframe. Preserve physical
/// custody, INSPACE state and every member/resource row; retire both control
/// identities together before the foreign key can clear only the ship.
pub async fn detach_controllers(ex: &(impl Executor + ?Sized), ships: &[i64]) -> Result<(), crate::Error> {
    let ids = controlled_by(ex, ships).await?;
    lock_bindings(ex, &ids, None).await?;
    ex.execute("UPDATE game.fighter_squadrons s SET controller_ship_id=NULL, controller_character_id=NULL, control_epoch=s.control_epoch+1, revision=s.revision+1, state=CASE WHEN i.flag_id=0 THEN 'INSPACE' ELSE 'EMPTY' END FROM game.items i WHERE i.item_id=s.item_id AND s.controller_ship_id=ANY($1)", &[&ships]).await?;
    clear_tubes(ex, &ids).await?;
    Ok(())
}

/// The carrier control and tube whose binding names this squadron, locked in
/// the caller's transaction. `roster_generation` is the durable roster the
/// captured members must still belong to. A tube row for another carrier is
/// not this squadron's binding and is reported as absent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub roster_generation: i64,
    pub controller_ship_id: Option<i64>,
    pub controller_character_id: Option<i64>,
    pub tube_flag: Option<i32>,
}

/// Locks the squadron root row and then its tube row, in that order. The
/// caller has locked the item row first when this runs inside the loss
/// transaction. No result means the squadron row is already gone.
pub async fn lock_binding(ex: &(impl Executor + ?Sized), squadron: i64) -> Result<Option<Binding>, crate::Error> {
    let Some(row) = ex.query_opt("SELECT roster_generation, controller_ship_id, controller_character_id FROM game.fighter_squadrons WHERE item_id=$1 FOR UPDATE", &[&squadron]).await? else {
        return Ok(None);
    };
    let controller_ship_id: Option<i64> = row.get("controller_ship_id");
    let tube = ex.query_opt("SELECT controller_ship_id, tube_flag FROM game.fighter_tubes WHERE squadron_id=$1 FOR UPDATE", &[&squadron]).await?;
    let tube_flag = tube.filter(|tube| Some(tube.get::<_, i64>("controller_ship_id")) == controller_ship_id).map(|tube| tube.get("tube_flag"));
    Ok(Some(Binding {
        roster_generation: row.get("roster_generation"), controller_ship_id,
        controller_character_id: row.get("controller_character_id"), tube_flag,
    }))
}

/// Lock every requested squadron before any associated or requested tube.
/// The caller has already locked the hull and all requested item rows.
pub async fn lock_bindings(ex: &(impl Executor + ?Sized), squadrons: &[i64], requested_tube: Option<(i64, i32)>) -> Result<Vec<(i64, Option<Binding>)>, crate::Error> {
    let mut ids = squadrons.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let rows = ex.query("SELECT item_id, roster_generation, controller_ship_id, controller_character_id FROM game.fighter_squadrons WHERE item_id=ANY($1) ORDER BY item_id FOR UPDATE", &[&ids]).await?;
    let ship = requested_tube.map(|value| value.0);
    let flag = requested_tube.map(|value| value.1);
    let tubes = ex.query("SELECT controller_ship_id, tube_flag, squadron_id FROM game.fighter_tubes WHERE squadron_id=ANY($1) OR (controller_ship_id=$2 AND tube_flag=$3) ORDER BY controller_ship_id, tube_flag FOR UPDATE", &[&ids, &ship, &flag]).await?;
    Ok(ids.into_iter().map(|id| {
        let binding = rows.iter().find(|row| row.get::<_, i64>("item_id") == id).map(|row| {
            let controller_ship_id: Option<i64> = row.get("controller_ship_id");
            let tube_flag = tubes.iter().find(|tube| tube.get::<_, Option<i64>>("squadron_id") == Some(id) && Some(tube.get::<_, i64>("controller_ship_id")) == controller_ship_id).map(|tube| tube.get("tube_flag"));
            Binding { roster_generation: row.get("roster_generation"), controller_ship_id, controller_character_id: row.get("controller_character_id"), tube_flag }
        });
        (id, binding)
    }).collect())
}

/// Whether any locked physical item has retained fighter state or loss history.
pub async fn has_history(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<bool, crate::Error> {
    Ok(ex.query_one("SELECT EXISTS (SELECT 1 FROM game.fighter_squadrons WHERE item_id=ANY($1)) OR EXISTS (SELECT 1 FROM game.fighter_member_losses WHERE squadron_id=ANY($1)) AS present", &[&ids]).await?.get("present"))
}

/// Count matching tube references without mutating their ownership.
pub async fn tube_count(ex: &(impl Executor + ?Sized), squadron: i64) -> Result<i64, crate::Error> {
    Ok(ex.query_one("SELECT count(*) AS count FROM game.fighter_tubes WHERE squadron_id=$1", &[&squadron]).await?.get("count"))
}

/// The squadron item row locked for one member-loss decrement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LockedItem {
    pub quantity: i64,
    pub owner_id: i64,
    pub type_id: i32,
    pub location_id: i64,
    pub flag_id: i32,
    pub singleton: bool,
}

/// Locks the squadron item. `game.items` remains the quantity authority.
pub async fn lock_item(ex: &(impl Executor + ?Sized), item: i64) -> Result<Option<LockedItem>, crate::Error> {
    Ok(ex.query_opt("SELECT quantity, owner_id, type_id, location_id, flag_id, singleton FROM game.items WHERE item_id=$1 FOR UPDATE", &[&item]).await?.map(|row| LockedItem {
        quantity: row.get("quantity"), owner_id: row.get("owner_id"), type_id: row.get("type_id"),
        location_id: row.get("location_id"), flag_id: row.get("flag_id"), singleton: row.get("singleton"),
    }))
}

/// One committed in-space fighter stack. Quantity stays the stack size; the
/// row is not split into one item per airframe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Positioned {
    pub item_id: i64,
    pub type_id: i32,
    pub owner_id: i64,
    pub quantity: i64,
    pub singleton: bool,
    pub pos: [f64; 3],
}

impl Positioned {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self {
            item_id: row.get("item_id"), type_id: row.get("type_id"), owner_id: row.get("owner_id"),
            quantity: row.get("quantity"), singleton: row.get("singleton"),
            pos: [row.get("x"), row.get("y"), row.get("z")],
        }
    }
}

fn finite(pos: [f64; 3]) -> bool { pos.iter().all(|value| value.is_finite()) }

/// Move one already-locked fighter stack into its system. The guarded predicate
/// is the captured tube custody, so an unconditional ship move is not reused.
pub async fn place(ex: &(impl Executor + ?Sized), item: i64, expected: &LockedItem, system: i64, pos: [f64; 3]) -> Result<bool, crate::Error> {
    if expected.quantity <= 0 || !expected.singleton || !finite(pos) { return Ok(false); }
    Ok(ex.execute("UPDATE game.items SET location_id=$8, flag_id=0, x=$9, y=$10, z=$11 WHERE item_id=$1 AND type_id=$2 AND owner_id=$3 AND location_id=$4 AND flag_id=$5 AND quantity=$6 AND singleton=$7 AND quantity > 0",
        &[&item, &expected.type_id, &expected.owner_id, &expected.location_id, &expected.flag_id, &expected.quantity, &expected.singleton, &system, &pos[0], &pos[1], &pos[2]]).await? == 1)
}

/// Canonical in-space fighter stacks. The squadron row supplies identity; a
/// missing attachment is absent here and refused by the caller.
pub async fn positioned(ex: &(impl Executor + ?Sized), system: i64) -> Result<Vec<Positioned>, crate::Error> {
    Ok(ex.query("SELECT i.item_id, i.type_id, i.owner_id, i.quantity, i.singleton, i.x, i.y, i.z FROM game.items i JOIN game.fighter_squadrons s ON s.item_id = i.item_id WHERE i.location_id=$1 AND i.flag_id=0 AND i.singleton AND i.quantity > 0 AND s.state='INSPACE' AND i.x > '-Infinity'::float8 AND i.x < 'Infinity'::float8 AND i.y > '-Infinity'::float8 AND i.y < 'Infinity'::float8 AND i.z > '-Infinity'::float8 AND i.z < 'Infinity'::float8 ORDER BY i.item_id", &[&system]).await?.iter().map(Positioned::from_row).collect())
}
