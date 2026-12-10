//! Shared funded corporation/freelance projects, reserved pools and earned rights.
//! Public APIs are projected by the runtime; freelance rows extend the same engine.
//! Callers own authorization, ordered admission, transactions, policies and notices.
pub mod instances;
pub mod pools;
pub mod participants;
pub mod receipts;
pub mod admission;
pub mod freelance;

use infinity_core::{binary_amount::rational::RationalAmount, isk::IskAmount};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectRow {
    pub id: String, pub corporation_id: i64, pub creator_id: i64, pub application: Vec<u8>,
    pub draft: String, pub namespace: String, pub version: String, pub created_at: i64,
    pub deadline: Option<i64>, pub finished_at: Option<i64>, pub status: String,
    pub target: u64, pub progress: u64, pub revision: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolRow {
    pub project_id: String, pub pool_index: i32, pub asset_id: String, pub rate_nanos: i128,
    pub reserved: IskAmount, pub allocated: IskAmount, pub paid: IskAmount, pub refunded: IskAmount,
    pub funding_key: i32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParticipantRow {
    pub project_id: String, pub character_id: i64, pub progress: u64, pub revision: i64,
    pub remainder: RationalAmount,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntitlementRow {
    pub project_id: String, pub pool_index: i32, pub character_id: i64,
    pub earned: IskAmount, pub paid: IskAmount, pub redeemed_units: u64,
}

fn invalid(error: impl Into<anyhow::Error>) -> crate::Error { crate::Error::Progress(error.into()) }
fn count(row: &tokio_postgres::Row, name: &str) -> Result<u64, crate::Error> {
    row.try_get::<_, &str>(name)?.parse().map_err(invalid)
}
fn money(row: &tokio_postgres::Row, name: &str) -> Result<IskAmount, crate::Error> {
    crate::dao::numeric::parse_isk(row.try_get(name)?)
}
