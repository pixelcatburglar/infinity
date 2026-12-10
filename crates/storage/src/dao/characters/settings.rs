//! Opaque character setting blobs for charMgr and fleet setup loading.
//! Uses `game.character_settings`; services validate the client size/format boundary.
//! This DAO does not decode YAML, cache settings or publish notifications.
use crate::{Error, Executor};

pub struct Setting {
    pub key: String,
    pub value: Vec<u8>,
    pub is_unicode: bool,
}

impl Setting {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { key: row.get("setting_key"), value: row.get("value"), is_unicode: row.get("is_unicode") }
    }
}

pub async fn get(ex: &(impl Executor + ?Sized), character: i64, key: &str) -> Result<Option<Setting>, Error> {
    Ok(ex.query_opt("SELECT setting_key, value, is_unicode FROM game.character_settings WHERE character_id = $1 AND setting_key = $2", &[&character, &key]).await?.as_ref().map(Setting::from_row))
}

pub async fn list(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Setting>, Error> {
    Ok(ex.query("SELECT setting_key, value, is_unicode FROM game.character_settings WHERE character_id = $1 ORDER BY setting_key", &[&character]).await?.iter().map(Setting::from_row).collect())
}

pub async fn set(ex: &(impl Executor + ?Sized), character: i64, key: &str, value: &[u8], is_unicode: bool) -> Result<(), Error> {
    ex.execute("INSERT INTO game.character_settings (character_id, setting_key, value, is_unicode) VALUES ($1, $2, $3, $4) ON CONFLICT (character_id, setting_key) DO UPDATE SET value = EXCLUDED.value, is_unicode = EXCLUDED.is_unicode", &[&character, &key, &value, &is_unicode]).await?;
    Ok(())
}

pub async fn delete(ex: &(impl Executor + ?Sized), character: i64, key: &str) -> Result<(), Error> {
    ex.execute("DELETE FROM game.character_settings WHERE character_id = $1 AND setting_key = $2", &[&character, &key]).await?;
    Ok(())
}
