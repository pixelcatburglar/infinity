//! Durable secure-container credentials and revision-bound session admission.
//! `invCacheContainer` supplies password kinds; services own hashing and policy.
//! `game.items` remains the custody authority; ALSC configuration shares this row.
use crate::Executor;

#[derive(Clone)]
pub struct Protection {
    pub revision: i64,
    pub general: Option<Vec<u8>>,
    pub configuration: Option<Vec<u8>>,
    pub config_flags: i32,
}

pub async fn get(ex: &(impl Executor + ?Sized), item: i64) -> Result<Option<Protection>, crate::Error> {
    Ok(ex.query_opt("SELECT item_id, revision, general_hash, configuration_hash, config_flags FROM game.secure_containers WHERE item_id=$1 FOR SHARE", &[&item]).await?.map(|row| Protection {
        revision: row.get("revision"), general: row.get("general_hash"), configuration: row.get("configuration_hash"), config_flags: row.get("config_flags"),
    }))
}

/// Only actual first assembly or packaged-unit deployment initializes a record.
pub async fn initialize(ex: &(impl Executor + ?Sized), item: i64) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.secure_containers(item_id) VALUES($1) ON CONFLICT DO NOTHING", &[&item]).await?;
    Ok(())
}

pub async fn set(ex: &(impl Executor + ?Sized), item: i64, revision: i64, which: i64, hash: &[u8]) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.secure_containers SET general_hash=CASE WHEN $3::bigint=1 THEN $4 ELSE general_hash END, configuration_hash=CASE WHEN $3::bigint=2 THEN $4 ELSE configuration_hash END, revision=revision+1 WHERE item_id=$1 AND revision=$2", &[&item,&revision,&which,&hash]).await? == 1)
}

pub async fn grant(ex: &(impl Executor + ?Sized), item: i64, character: i64, session: i64, owner: i64, which: i64, revision: i64) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.secure_container_access(item_id,character_id,session_id,owner_id,password_kind,revision) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(item_id,character_id,password_kind) DO UPDATE SET session_id=EXCLUDED.session_id,owner_id=EXCLUDED.owner_id,revision=EXCLUDED.revision", &[&item,&character,&session,&owner,&which,&revision]).await?;
    Ok(())
}

pub async fn admitted(ex: &(impl Executor + ?Sized), item: i64, character: i64, session: i64, owner: i64, which: i64, revision: i64) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.secure_container_access WHERE item_id=$1 AND character_id=$2 AND session_id=$3 AND owner_id=$4 AND password_kind=$5 AND revision=$6", &[&item,&character,&session,&owner,&which,&revision]).await?.is_some())
}

pub async fn configure(ex: &(impl Executor + ?Sized), item: i64, revision: i64, flags: i32) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.secure_containers SET config_flags=$3, revision=revision+1 WHERE item_id=$1 AND revision=$2", &[&item, &revision, &flags]).await? == 1)
}
