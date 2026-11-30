//! Jump clone, ship-carrier and vat arrival persistence in game tables.
//! Client policy, transactions and notifications belong to jumpCloneSvc callers.
//! `character_state` is the nonlocking read. A caller that starts its transaction
//! at repeatable read sees one committed snapshot of this row, the clone rows
//! and their implants. It does not request a mutation row lock. `lock_character` remains
//! the mutation lock.
use crate::Executor;
use tokio_postgres::Row;

/// Where one jump clone is installed; `game.jump_clones.location_kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneLocation { Station, Ship }
pub struct CloneRow { pub clone_id: i64, pub owner_id: i64, pub location_id: i64, pub kind: CloneLocation, pub name: String }
impl CloneRow {
    fn from_row(r: &Row) -> Self {
        Self {
            clone_id: r.get("clone_id"), owner_id: r.get("owner_id"), location_id: r.get("location_id"),
            kind: match r.get::<_, &str>("location_kind") {
                "station" => CloneLocation::Station,
                "ship" => CloneLocation::Ship,
                other => unreachable!("jump_clones_location_shape_check kind: {other}"),
            },
            name: r.get("name"),
        }
    }
}
pub struct CharacterState { pub ship_id: Option<i64>, pub station_id: Option<i64>, pub last_clone_jump: Option<i64> }
impl CharacterState { fn from_row(r: &Row) -> Self { Self { ship_id: r.get("ship_id"), station_id: r.get("station_id"), last_clone_jump: r.get("last_clone_jump") } } }
/// The recovered shape of `game.clone_arrivals`. A vat row names the real
/// target clone it restored; a recloner row names the original absolute
/// protection deadline, whether a first successful action consumed it, and
/// the action token that consumed it. The two shapes never mix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArrivalKind {
    Vat { target_clone_id: i64 },
    Recloner { protection_until: i64, consumed: bool, action: Option<i64> },
}

/// Recovery evidence for one committed arrival into space in
/// `game.clone_arrivals`; source capsule, target clone and carrier stay
/// historical scalars because their deletion is part of the operation.
#[derive(Clone)]
pub struct ArrivalRow {
    pub character_id: i64,
    pub capsule_id: i64,
    pub source_capsule_id: i64,
    pub carrier_ship_id: i64,
    pub solar_system_id: i64,
    pub x: f64, pub y: f64, pub z: f64,
    pub created_at: i64,
    pub kind: ArrivalKind,
}
impl ArrivalRow {
    fn from_row(r: &Row) -> Self {
        let kind = match r.get::<_, &str>("arrival_kind") {
            "vat" => ArrivalKind::Vat { target_clone_id: r.get("target_clone_id") },
            "recloner" => ArrivalKind::Recloner {
                protection_until: r.get("protection_until"),
                consumed: r.get("protection_consumed"),
                action: r.get("protection_action"),
            },
            other => unreachable!("clone_arrivals_kind_shape_check kind: {other}"),
        };
        Self {
            character_id: r.get("character_id"), capsule_id: r.get("capsule_id"),
            source_capsule_id: r.get("source_capsule_id"),
            carrier_ship_id: r.get("carrier_ship_id"), solar_system_id: r.get("solar_system_id"),
            x: r.get("x"), y: r.get("y"), z: r.get("z"), created_at: r.get("created_at"), kind,
        }
    }
}

/// The exact committed arrival an uncertain first action must resolve against.
/// Distinct from [`current_arrival`] so a newer arrival is never mistaken for
/// the one an action's receipt belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArrivalIdentity {
    pub character: i64,
    pub capsule: i64,
    pub source_capsule: i64,
    pub created_at: i64,
}

const ARRIVAL_COLUMNS: &str = "character_id, capsule_id, source_capsule_id, target_clone_id, carrier_ship_id, solar_system_id, x, y, z, created_at, arrival_kind, protection_until, protection_consumed, protection_action";
/// Caller holds the transaction for all subsequent clone and item locks.
pub async fn lock_character(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Option<CharacterState>, crate::Error> {
    Ok(ex.query_opt("SELECT ship_id, station_id, last_clone_jump FROM game.characters WHERE character_id=$1 FOR UPDATE", &[&owner]).await?.as_ref().map(CharacterState::from_row))
}
/// The same character columns without a row lock. The caller's transaction
/// chooses the snapshot; this statement does not.
pub async fn character_state(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Option<CharacterState>, crate::Error> {
    Ok(ex.query_opt("SELECT ship_id, station_id, last_clone_jump FROM game.characters WHERE character_id=$1", &[&owner]).await?.as_ref().map(CharacterState::from_row))
}
pub async fn clones(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Vec<CloneRow>, crate::Error> {
    Ok(ex.query("SELECT clone_id, owner_id, location_id, location_kind, name FROM game.jump_clones WHERE owner_id=$1 ORDER BY clone_id", &[&owner]).await?.iter().map(CloneRow::from_row).collect())
}
pub async fn lock_clones(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Vec<CloneRow>, crate::Error> {
    Ok(ex.query("SELECT clone_id, owner_id, location_id, location_kind, name FROM game.jump_clones WHERE owner_id=$1 ORDER BY clone_id FOR UPDATE", &[&owner]).await?.iter().map(CloneRow::from_row).collect())
}
/// Clones installed on any of the given carrier ships, ordered by clone ID.
/// Discovery for carrier cleanup before the first character or item lock.
pub async fn carrier_clones(ex: &(impl Executor + ?Sized), carriers: &[i64]) -> Result<Vec<CloneRow>, crate::Error> {
    Ok(ex.query("SELECT clone_id, owner_id, location_id, location_kind, name FROM game.jump_clones WHERE carrier_ship_id = ANY($1) ORDER BY clone_id", &[&carriers]).await?.iter().map(CloneRow::from_row).collect())
}
pub async fn create(ex: &(impl Executor + ?Sized), owner: i64, location: i64) -> Result<CloneRow, crate::Error> {
    Ok(CloneRow::from_row(&ex.query_one("INSERT INTO game.jump_clones (owner_id, location_id) VALUES ($1,$2) RETURNING clone_id, owner_id, location_id, location_kind, name", &[&owner, &location]).await?))
}
/// Installs an empty clone on a carrier ship; the carrier item is the location.
pub async fn create_on_ship(ex: &(impl Executor + ?Sized), owner: i64, carrier: i64) -> Result<CloneRow, crate::Error> {
    Ok(CloneRow::from_row(&ex.query_one("INSERT INTO game.jump_clones (owner_id, location_id, location_kind, carrier_ship_id) VALUES ($1,$2,'ship',$2) RETURNING clone_id, owner_id, location_id, location_kind, name", &[&owner, &carrier]).await?))
}
pub async fn destroy(ex: &(impl Executor + ?Sized), clone_id: i64, owner: i64) -> Result<u64, crate::Error> {
    ex.execute("DELETE FROM game.jump_clones WHERE clone_id=$1 AND owner_id=$2", &[&clone_id, &owner]).await
}
pub async fn rename(ex: &(impl Executor + ?Sized), clone_id: i64, owner: i64, name: &str) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.jump_clones SET name=$3 WHERE clone_id=$1 AND owner_id=$2", &[&clone_id, &owner, &name]).await
}
/// Replaces the character's current arrival receipt inside the caller's
/// transaction. A later committed arrival overwrites the earlier evidence; a
/// genuinely new capsule resets any prior consumed/token state with its own
/// shape, so an old consumption can never leak onto it.
pub async fn record_arrival(ex: &(impl Executor + ?Sized), arrival: &ArrivalRow) -> Result<(), crate::Error> {
    let (kind, target, until, consumed, action) = match arrival.kind {
        ArrivalKind::Vat { target_clone_id } => ("vat", Some(target_clone_id), None, false, None),
        ArrivalKind::Recloner { protection_until, consumed, action } => ("recloner", None, Some(protection_until), consumed, action),
    };
    ex.execute("INSERT INTO game.clone_arrivals (character_id, capsule_id, source_capsule_id, target_clone_id, carrier_ship_id, solar_system_id, x, y, z, created_at, arrival_kind, protection_until, protection_consumed, protection_action) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14) ON CONFLICT (character_id) DO UPDATE SET capsule_id=EXCLUDED.capsule_id, source_capsule_id=EXCLUDED.source_capsule_id, target_clone_id=EXCLUDED.target_clone_id, carrier_ship_id=EXCLUDED.carrier_ship_id, solar_system_id=EXCLUDED.solar_system_id, x=EXCLUDED.x, y=EXCLUDED.y, z=EXCLUDED.z, created_at=EXCLUDED.created_at, arrival_kind=EXCLUDED.arrival_kind, protection_until=EXCLUDED.protection_until, protection_consumed=EXCLUDED.protection_consumed, protection_action=EXCLUDED.protection_action", &[&arrival.character_id, &arrival.capsule_id, &arrival.source_capsule_id, &target, &arrival.carrier_ship_id, &arrival.solar_system_id, &arrival.x, &arrival.y, &arrival.z, &arrival.created_at, &kind, &until, &consumed, &action]).await?;
    Ok(())
}
/// The receipt only while the character still boards the arrival capsule in
/// the recorded system; any later state change makes it inadmissible evidence.
pub async fn current_arrival(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<ArrivalRow>, crate::Error> {
    Ok(ex.query_opt("SELECT a.character_id, a.capsule_id, a.source_capsule_id, a.target_clone_id, a.carrier_ship_id, a.solar_system_id, a.x, a.y, a.z, a.created_at, a.arrival_kind, a.protection_until, a.protection_consumed, a.protection_action FROM game.clone_arrivals a JOIN game.characters c ON c.character_id=a.character_id WHERE a.character_id=$1 AND c.ship_id=a.capsule_id AND c.station_id IS NULL AND c.solar_system_id=a.solar_system_id", &[&character]).await?.as_ref().map(ArrivalRow::from_row))
}

/// Read one arrival by its exact committed identity, regardless of the
/// character's current selection. An uncertain first action resolves its
/// receipt through this, never through whatever is current now.
pub async fn arrival_by_identity(ex: &(impl Executor + ?Sized), id: ArrivalIdentity) -> Result<Option<ArrivalRow>, crate::Error> {
    let sql = format!("SELECT {ARRIVAL_COLUMNS} FROM game.clone_arrivals WHERE character_id=$1 AND capsule_id=$2 AND source_capsule_id=$3 AND created_at=$4");
    Ok(ex.query_opt(&sql, &[&id.character, &id.capsule, &id.source_capsule, &id.created_at]).await?.as_ref().map(ArrivalRow::from_row))
}

/// Guardedly record the one successful first action that consumes a recloner
/// arrival's protection. The UPDATE proves the exact identity, kind, original
/// deadline and unconsumed state, and the character still selecting that
/// capsule in that system undocked. It leaves the deadline unchanged and never
/// converts a mismatch into success.
pub async fn consume_arrival(ex: &(impl Executor + ?Sized), id: ArrivalIdentity, system: i64, deadline: i64, action: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.clone_arrivals a SET protection_consumed = true, protection_action = $5 FROM game.characters c WHERE a.character_id = $1 AND a.capsule_id = $2 AND a.source_capsule_id = $3 AND a.created_at = $4 AND a.arrival_kind = 'recloner' AND a.protection_consumed = false AND a.protection_until = $6 AND a.solar_system_id = $7 AND c.character_id = a.character_id AND c.ship_id = a.capsule_id AND c.station_id IS NULL AND NOT c.deleted AND c.solar_system_id = a.solar_system_id", &[&id.character, &id.capsule, &id.source_capsule, &id.created_at, &action, &deadline, &system]).await? == 1)
}

/// Remove the original recloner receipt when the old incarnation leaves space.
/// A vat receipt and unrelated characters are never touched.
pub async fn end_recloner_arrival(ex: &(impl Executor + ?Sized), character: i64, capsule: i64) -> Result<(), crate::Error> {
    ex.execute("DELETE FROM game.clone_arrivals WHERE character_id=$1 AND capsule_id=$2 AND arrival_kind='recloner'", &[&character, &capsule]).await?;
    Ok(())
}

/// Move the character to a station clone or into space beside a ship clone.
/// `station` is `None` only for the ship destination; the source must still be
/// the expected capsule at the expected station.
pub async fn jump(ex: &(impl Executor + ?Sized), owner: i64, capsule: i64, station: Option<i64>, system: i64, constellation: i64, region: i64, expected_ship: i64, expected_station: i64, now: Option<i64>) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.characters SET ship_id=$2, station_id=$3, solar_system_id=$4, constellation_id=$5, region_id=$6, last_clone_jump=COALESCE($7,last_clone_jump) WHERE character_id=$1 AND ship_id=$8 AND station_id=$9", &[&owner, &capsule, &station, &system, &constellation, &region, &now, &expected_ship, &expected_station]).await
}
pub async fn reset_last_jump(ex: &(impl Executor + ?Sized), owner: i64) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.characters SET last_clone_jump=NULL WHERE character_id=$1", &[&owner]).await
}
pub async fn defer_location(ex: &(impl Executor + ?Sized)) -> Result<(), crate::Error> {
    ex.execute("SET CONSTRAINTS game.jump_clones_owner_location_key DEFERRED", &[]).await?; Ok(())
}
pub async fn restore_location(ex: &(impl Executor + ?Sized)) -> Result<(), crate::Error> {
    ex.execute("SET CONSTRAINTS game.jump_clones_owner_location_key IMMEDIATE", &[]).await?; Ok(())
}

