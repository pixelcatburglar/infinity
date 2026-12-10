//! Appearance permissions and identity updates for character creation services.
//! Mirrors paperdoll/common/state.py and ccSvc.py; reads and writes game.characters.
//! Transactions, SDE validation, blob interpretation and notifications belong to services.
use crate::{Error, Executor};
use tokio_postgres::Row;

pub struct Character {
    pub character_id: i64,
    pub name: String,
    pub gender_id: i32,
    pub bloodline_id: i32,
    pub race_id: i32,
    pub paperdoll_state: i32,
    pub appearance: Option<Vec<u8>>,
}
impl Character {
    fn from_row(row: &Row) -> Self {
        Self {
            character_id: row.get("character_id"), name: row.get("name"),
            gender_id: row.get("gender_id"), bloodline_id: row.get("bloodline_id"),
            race_id: row.get("race_id"), paperdoll_state: row.get("paperdoll_state"),
            appearance: row.get("appearance"),
        }
    }
}

/// Lock the single account-owned, nondeleted character before editing its appearance.
pub async fn locked(ex: &(impl Executor + ?Sized), character: i64, user: i64) -> Result<Option<Character>, Error> {
    Ok(ex.query_opt("SELECT character_id, name, gender_id, bloodline_id, race_id, paperdoll_state, appearance FROM game.characters WHERE character_id = $1 AND user_id = $2 AND NOT deleted FOR UPDATE", &[&character, &user]).await?.as_ref().map(Character::from_row))
}

pub async fn state(ex: &(impl Executor + ?Sized), character: i64, user: i64) -> Result<Option<i32>, Error> {
    Ok(ex.query_opt("SELECT paperdoll_state FROM game.characters WHERE character_id = $1 AND user_id = $2 AND NOT deleted", &[&character, &user]).await?.map(|row| row.get("paperdoll_state")))
}

pub async fn gender(ex: &(impl Executor + ?Sized), character: i64, user: i64, expected: i32, gender: i32) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.characters SET gender_id = $4 WHERE character_id = $1 AND user_id = $2 AND NOT deleted AND paperdoll_state = $3", &[&character, &user, &expected, &gender]).await? == 1)
}

pub async fn bloodline(ex: &(impl Executor + ?Sized), character: i64, user: i64, expected: i32, bloodline: i32, next_state: i32) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.characters SET bloodline_id = $4, paperdoll_state = $5 WHERE character_id = $1 AND user_id = $2 AND NOT deleted AND paperdoll_state = $3", &[&character, &user, &expected, &bloodline, &next_state]).await? == 1)
}

/// Save both genuine blobs and consume only the permission selected by the service.
pub async fn store_doll(ex: &(impl Executor + ?Sized), character: i64, user: i64, expected: i32, next_state: i32, appearance: &[u8], portrait: &[u8]) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.characters SET appearance = $5, portrait = $6, paperdoll_state = $4 WHERE character_id = $1 AND user_id = $2 AND NOT deleted AND paperdoll_state = $3", &[&character, &user, &expected, &next_state, &appearance, &portrait]).await? == 1)
}

pub async fn grant(ex: &(impl Executor + ?Sized), character: i64, state: i32) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.characters SET paperdoll_state = $2 WHERE character_id = $1 AND NOT deleted", &[&character, &state]).await? == 1)
}
