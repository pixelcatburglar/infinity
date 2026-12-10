//! Persistent industry binding preference for the client's soulBound service.
//! Uses game.characters; session validation and transaction ownership belong to callers.
use crate::{Error, Executor};

pub async fn industry_filter(ex: &(impl Executor + ?Sized), character: i64) -> Result<bool, Error> {
    let row = ex.query_one("SELECT industry_use_soul_bound FROM game.characters WHERE character_id = $1", &[&character]).await?;
    Ok(row.get("industry_use_soul_bound"))
}

pub async fn set_industry_filter(ex: &(impl Executor + ?Sized), character: i64, enabled: bool) -> Result<(), Error> {
    ex.execute("UPDATE game.characters SET industry_use_soul_bound = $2 WHERE character_id = $1", &[&character, &enabled]).await?;
    Ok(())
}
