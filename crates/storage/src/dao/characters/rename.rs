//! Rename grants and guarded name changes in game.characters.
//! Mirrors characterRenameMgr and charMgr storage needs; no wire values or policy.
//! Transactions, authorization and post-commit effects belong to the service.
use crate::{Error, Executor};

pub struct Details {
    pub chances: i64,
}
impl Details {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { chances: row.get("rename_chances") }
    }
}

pub async fn details(ex: &(impl Executor + ?Sized), character: i64, user: i64) -> Result<Option<Details>, Error> {
    Ok(ex.query_opt("SELECT rename_chances::bigint AS rename_chances FROM game.characters WHERE character_id = $1 AND user_id = $2 AND NOT deleted", &[&character, &user]).await?.as_ref().map(Details::from_row))
}

pub async fn lock_selected(ex: &(impl Executor + ?Sized), character: i64, user: i64) -> Result<Option<Details>, Error> {
    Ok(ex.query_opt("SELECT rename_chances::bigint AS rename_chances FROM game.characters WHERE character_id = $1 AND user_id = $2 AND NOT deleted FOR UPDATE", &[&character, &user]).await?.as_ref().map(Details::from_row))
}

pub struct Renamed {
    pub name: String,
    pub gender_id: i32,
    pub bloodline_id: i32,
    pub chances: i64,
}
impl Renamed {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { name: row.get("name"), gender_id: row.get("gender_id"), bloodline_id: row.get("bloodline_id"), chances: row.get("rename_chances") }
    }
}

pub async fn rename(ex: &(impl Executor + ?Sized), character: i64, user: i64, name: &str) -> Result<Option<Renamed>, Error> {
    Ok(ex.query_opt("UPDATE game.characters SET name = $3, rename_chances = rename_chances - 1 WHERE character_id = $1 AND user_id = $2 AND NOT deleted AND rename_chances > 0 RETURNING name, gender_id, bloodline_id, rename_chances::bigint AS rename_chances", &[&character, &user, &name]).await?.as_ref().map(Renamed::from_row))
}

pub async fn grant(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("UPDATE game.characters SET rename_chances = rename_chances + 1 WHERE character_id = $1 AND NOT deleted AND rename_chances < $2 RETURNING rename_chances::bigint AS rename_chances", &[&character, &i32::MAX]).await?.map(|row| row.get("rename_chances")))
}
