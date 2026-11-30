//! Raw persisted NPC standings shared by authorization and economy fees.
//! Uses game.standings; skill bonuses and live mission policy remain with their owners.
use infinity_storage::Executor;
use crate::call::{db_err, CallError};

pub async fn standing(db: &(impl Executor + ?Sized), char_id: i64, from: i64) -> Result<f64, CallError> {
    Ok(infinity_storage::dao::characters::standings::standing(db, char_id, from).await.map_err(db_err)?.unwrap_or(0.0))
}
