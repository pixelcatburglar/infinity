//! Killmail and immutable war affiliation snapshots in `game.killmails`.
//! This DAO has no direct client mirror or wire contract; the owning service handles those.
//! Transactions, security policy and notifications are not handled here.
//! Character combat logs page final blows and character victims separately, excluding
//! private unpiloted-asset reports; the original blobs and affiliation snapshots are retained.

use crate::Executor;
use tokio_postgres::Row;

pub mod wars;
pub mod loss;
#[cfg(feature = "test-support")]
pub mod testing;

pub async fn victim_exists(ex: &(impl Executor + ?Sized), ship: i64) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.killmails WHERE victim_item_id=$1", &[&ship]).await?.is_some())
}


/// Report typing: the ordinary piloted report keeps `victim_id` as the dead
/// pilot and `victim_character_id` equal to it; the private unpiloted-asset
/// report indexes the real owner in `victim_id` and leaves
/// `victim_character_id` NULL so no pilot death is implied.
pub const REPORT_PILOTED: i16 = 0;
pub const REPORT_UNPILOTED_ASSET: i16 = 1;

pub struct NewKillmail<'a> {
    pub now: i64,
    pub system: i64,
    pub victim: i64,
    pub victim_item_id: Option<i64>,
    pub victim_corp: i64,
    pub victim_alliance: Option<i64>,
    pub ship_type: i32,
    pub damage_taken: f64,
    pub final_char: Option<i64>,
    pub final_corp: Option<i64>,
    pub final_alliance: Option<i64>,
    pub final_ship_type: i32,
    pub final_weapon_type: i32,
    pub final_damage: f64,
    pub final_sec: f64,
    pub isk_lost: f64,
    pub involved: &'a [i64],
    pub blob: &'a str,
    pub report_kind: i16,
    pub victim_character_id: Option<i64>,
}

struct KillId {
    kill_id: i64,
}

impl KillId {
    fn from_row(r: &Row) -> Self {
        Self { kill_id: r.get("kill_id") }
    }
}

pub async fn insert(ex: &(impl Executor + ?Sized), k: &NewKillmail<'_>) -> Result<i64, crate::Error> {
    let row = ex.query_one(
        "INSERT INTO game.killmails (kill_time, solar_system_id, victim_id, victim_corp_id, victim_ship_type, damage_taken, final_char_id,
                                         final_corp_id, final_ship_type, final_weapon_type, final_damage, final_sec_status, isk_lost,
                                         attacker_ids, blob, victim_alliance_id, final_alliance_id, victim_item_id, report_kind, victim_character_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20) RETURNING kill_id",
        &[
            &k.now, &k.system, &k.victim, &k.victim_corp, &k.ship_type, &k.damage_taken, &k.final_char,
            &k.final_corp, &k.final_ship_type, &k.final_weapon_type, &k.final_damage, &k.final_sec,
            &k.isk_lost, &k.involved, &k.blob, &k.victim_alliance, &k.final_alliance, &k.victim_item_id,
            &k.report_kind, &k.victim_character_id,
        ],
    ).await?;
    Ok(KillId::from_row(&row).kill_id)
}

pub enum Filter {
    Kills,
    Losses,
    AssetLosses,
    Id,
}

pub struct Killmail {
    pub kill_id: i64,
    pub kill_time: i64,
    pub solar_system_id: i64,
    pub victim_id: i64,
    pub victim_corp_id: i64,
    pub victim_alliance_id: Option<i64>,
    pub victim_ship_type: i32,
    pub damage_taken: f64,
    pub final_char_id: Option<i64>,
    pub final_corp_id: Option<i64>,
    pub final_alliance_id: Option<i64>,
    pub final_ship_type: i32,
    pub final_weapon_type: i32,
    pub final_damage: f64,
    pub final_sec_status: f64,
    pub isk_lost: f64,
    pub blob: String,
    pub report_kind: i16,
    pub victim_character_id: Option<i64>,
}

impl Killmail {
    pub(super) fn from_row(r: &Row) -> Self {
        Self {
            kill_id: r.get("kill_id"),
            kill_time: r.get("kill_time"),
            solar_system_id: r.get("solar_system_id"),
            victim_id: r.get("victim_id"),
            victim_corp_id: r.get("victim_corp_id"),
            victim_alliance_id: r.get("victim_alliance_id"),
            victim_ship_type: r.get("victim_ship_type"),
            damage_taken: r.get("damage_taken"),
            final_char_id: r.get("final_char_id"),
            final_corp_id: r.get("final_corp_id"),
            final_alliance_id: r.get("final_alliance_id"),
            final_ship_type: r.get("final_ship_type"),
            final_weapon_type: r.get("final_weapon_type"),
            final_damage: r.get("final_damage"),
            final_sec_status: r.get("final_sec_status"),
            report_kind: r.get("report_kind"),
            victim_character_id: r.get("victim_character_id"),
            isk_lost: r.get("isk_lost"),
            blob: r.get("blob"),
        }
    }
}

pub async fn list(ex: &(impl Executor + ?Sized), filter: Filter, key: i64, before: Option<i64>, num: i64) -> Result<Vec<Killmail>, crate::Error> {
    let condition = match filter {
        Filter::Kills => "$1 = ANY(attacker_ids) AND report_kind = 0",
        Filter::Losses => "victim_id = $1",
        Filter::AssetLosses => "victim_id = $1 AND report_kind = 1",
        Filter::Id => "kill_id = $1",
    };
    list_with_condition(ex, condition, key, before, num, None).await
}

/// Final blows in a character combat log, independently paged by exclusive kill ID.
pub async fn recent_final_kills(ex: &(impl Executor + ?Sized), character: i64, before: Option<i64>, num: i64) -> Result<Vec<Killmail>, crate::Error> {
    list_with_condition(ex, "final_char_id = $1", character, before, num, Some(REPORT_UNPILOTED_ASSET)).await
}

/// Character losses, not reports whose unpiloted asset owner matches the character.
pub async fn recent_character_losses(ex: &(impl Executor + ?Sized), character: i64, before: Option<i64>, num: i64) -> Result<Vec<Killmail>, crate::Error> {
    list_with_condition(ex, "victim_character_id = $1", character, before, num, Some(REPORT_UNPILOTED_ASSET)).await
}

async fn list_with_condition(ex: &(impl Executor + ?Sized), condition: &str, key: i64, before: Option<i64>, num: i64, excluded_kind: Option<i16>) -> Result<Vec<Killmail>, crate::Error> {
    let rows = ex.query(
        &format!("SELECT kill_id, kill_time, solar_system_id, victim_id, victim_corp_id, victim_ship_type, damage_taken, final_char_id,
                        final_corp_id, final_ship_type, final_weapon_type, final_damage, final_sec_status, isk_lost, blob,
                        victim_alliance_id, final_alliance_id, report_kind, victim_character_id
                 FROM game.killmails WHERE {condition} AND ($2::bigint IS NULL OR kill_id < $2)
                   AND ($4::smallint IS NULL OR report_kind <> $4) ORDER BY kill_id DESC LIMIT $3"),
        &[&key, &before, &num, &excluded_kind],
    ).await?;
    Ok(rows.iter().map(Killmail::from_row).collect())
}
