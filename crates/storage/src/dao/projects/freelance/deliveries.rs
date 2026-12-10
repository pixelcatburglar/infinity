//! Persistent station-delivery custody and terminal results for freelance itemdelivery.
//! Uses game.freelance_project_deliveries and the canonical item ID sequence.
//! Item movement, authorization, scheduler and notices remain in the caller's transaction.
use crate::{Error, Executor};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub id: String,
    pub project_id: String,
    pub character_id: i64,
    pub owner_id: i64,
    pub source_item_id: i64,
    pub source_location: i64,
    pub source_flag: i32,
    pub station_id: i64,
    pub escrow_location: i64,
    pub escrow_item_id: i64,
    pub type_id: i32,
    pub requested: i64,
    pub accepted: i64,
    pub returned: i64,
    pub participation_epoch: i64,
    pub status: String,
    pub created_at: i64,
    pub settled_at: Option<i64>,
}
impl Delivery {
    fn from_row(row: &tokio_postgres::Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get("delivery_id")?, project_id: row.try_get("project_id")?,
            character_id: row.try_get("character_id")?, owner_id: row.try_get("owner_id")?,
            source_item_id: row.try_get("source_item_id")?, source_location: row.try_get("source_location")?,
            source_flag: row.try_get("source_flag")?, station_id: row.try_get("station_id")?,
            escrow_location: row.try_get("escrow_location")?, escrow_item_id: row.try_get("escrow_item_id")?,
            type_id: row.try_get("type_id")?, requested: row.try_get("requested")?,
            accepted: row.try_get("accepted")?, returned: row.try_get("returned")?,
            participation_epoch: row.try_get("participation_epoch")?, status: row.try_get("status")?,
            created_at: row.try_get("created_at")?, settled_at: row.try_get("settled_at")?,
        })
    }
}

pub async fn get(ex: &(impl Executor + ?Sized), id: &str) -> Result<Option<Delivery>, Error> {
    ex.query_opt("SELECT delivery_id::text AS delivery_id,project_id::text AS project_id,character_id,owner_id,source_item_id,source_location,source_flag,station_id,escrow_location,escrow_item_id,type_id,requested,accepted,returned,participation_epoch,status,created_at,settled_at FROM game.freelance_project_deliveries WHERE delivery_id=$1::text::uuid", &[&id])
        .await?.as_ref().map(Delivery::from_row).transpose()
}
/// Caller locks the funded project first, then this custody row, then physical items.
pub async fn lock(ex: &(impl Executor + ?Sized), id: &str) -> Result<Option<Delivery>, Error> {
    ex.query_opt("SELECT delivery_id::text AS delivery_id,project_id::text AS project_id,character_id,owner_id,source_item_id,source_location,source_flag,station_id,escrow_location,escrow_item_id,type_id,requested,accepted,returned,participation_epoch,status,created_at,settled_at FROM game.freelance_project_deliveries WHERE delivery_id=$1::text::uuid FOR UPDATE", &[&id])
        .await?.as_ref().map(Delivery::from_row).transpose()
}
pub async fn allocate_location(ex: &(impl Executor + ?Sized)) -> Result<i64, Error> {
    Ok(ex.query_one("SELECT nextval('game.items_item_id_seq') AS item_id", &[]).await?.try_get("item_id")?)
}
pub async fn insert(ex: &(impl Executor + ?Sized), row: &Delivery) -> Result<bool, Error> {
    Ok(ex.execute(
        "INSERT INTO game.freelance_project_deliveries(delivery_id,project_id,character_id,owner_id,source_item_id,source_location,source_flag,station_id,escrow_location,escrow_item_id,type_id,requested,participation_epoch,status,created_at) VALUES($1::text::uuid,$2::text::uuid,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'escrowed',$14) ON CONFLICT DO NOTHING",
        &[&row.id,&row.project_id,&row.character_id,&row.owner_id,&row.source_item_id,&row.source_location,&row.source_flag,&row.station_id,&row.escrow_location,&row.escrow_item_id,&row.type_id,&row.requested,&row.participation_epoch,&row.created_at],
    ).await? == 1)
}
/// Terminal counts and custody release are guarded together; all physical moves precede this write.
pub async fn finish(ex: &(impl Executor + ?Sized), row: &Delivery, accepted: i64, at: i64) -> Result<bool, Error> {
    let status = if accepted > 0 { "succeeded" } else { "failed" };
    Ok(ex.execute(
        "UPDATE game.freelance_project_deliveries SET accepted=$2::bigint,returned=requested-$2::bigint,status=$3,settled_at=$4 WHERE delivery_id=$1::text::uuid AND status='escrowed' AND requested=$5 AND escrow_item_id=$6 AND $2::bigint BETWEEN 0 AND requested",
        &[&row.id,&accepted,&status,&at,&row.requested,&row.escrow_item_id],
    ).await? == 1)
}
