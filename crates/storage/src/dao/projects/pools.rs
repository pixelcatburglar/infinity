//! Reserved corporation project pools and guarded cash conservation.
//! Uses game.corporation_project_pools; canonical wallet services perform actual transfers.
use crate::Executor;
use super::{PoolRow, money};
use infinity_core::isk::IskAmount;
const COLUMNS: &str = "project_id::text AS project_id,pool_index,asset_id::text AS asset_id,rate_nanos::text AS rate_nanos,reserved::text AS reserved,allocated::text AS allocated,paid::text AS paid,refunded::text AS refunded,funding_key";
impl PoolRow {
    fn from_row(r: &tokio_postgres::Row) -> Result<Self, crate::Error> {
        Ok(Self { project_id:r.try_get("project_id")?,pool_index:r.try_get("pool_index")?,asset_id:r.try_get("asset_id")?,rate_nanos:r.try_get::<_,&str>("rate_nanos")?.parse().map_err(super::invalid)?,reserved:money(r,"reserved")?,allocated:money(r,"allocated")?,paid:money(r,"paid")?,refunded:money(r,"refunded")?,funding_key:r.try_get("funding_key")? })
    }
}
pub async fn for_project(ex: &(impl Executor + ?Sized), id: &str) -> Result<Vec<PoolRow>, crate::Error> {
    ex.query(&format!("SELECT {COLUMNS} FROM game.corporation_project_pools WHERE project_id=$1::text::uuid ORDER BY pool_index"), &[&id]).await?.iter().map(PoolRow::from_row).collect()
}
pub async fn insert(ex: &(impl Executor + ?Sized), row: &PoolRow) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.corporation_project_pools(project_id,pool_index,asset_id,rate_nanos,reserved,allocated,paid,refunded,funding_key) VALUES($1::text::uuid,$2,$3::text::uuid,$4::text::numeric,$5::text::numeric,$6::text::numeric,$7::text::numeric,$8::text::numeric,$9)", &[&row.project_id,&row.pool_index,&row.asset_id,&row.rate_nanos.to_string(),&row.reserved.decimal(),&row.allocated.decimal(),&row.paid.decimal(),&row.refunded.decimal(),&row.funding_key]).await?;
    Ok(())
}
pub async fn allocate(ex: &(impl Executor + ?Sized), id: &str, index: i32, amount: IskAmount) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.corporation_project_pools SET allocated=allocated+$3::text::numeric WHERE project_id=$1::text::uuid AND pool_index=$2 AND $3::text::numeric>=0 AND reserved-refunded-allocated >= $3::text::numeric", &[&id,&index,&amount.decimal()]).await? == 1)
}
pub async fn record_payment(ex: &(impl Executor + ?Sized), id: &str, index: i32, amount: IskAmount) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.corporation_project_pools SET paid=paid+$3::text::numeric WHERE project_id=$1::text::uuid AND pool_index=$2 AND $3::text::numeric>=0 AND allocated-paid >= $3::text::numeric", &[&id,&index,&amount.decimal()]).await? == 1)
}
/// Only unallocated principal is refundable; unpaid earned cents stay reserved.
pub async fn refund(ex: &(impl Executor + ?Sized), id: &str, index: i32, expected: IskAmount, amount: IskAmount) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.corporation_project_pools SET refunded=refunded+$4::text::numeric WHERE project_id=$1::text::uuid AND pool_index=$2 AND refunded=$3::text::numeric AND $4::text::numeric>=0 AND reserved-allocated-refunded=$4::text::numeric", &[&id,&index,&expected.decimal(),&amount.decimal()]).await? == 1)
}
