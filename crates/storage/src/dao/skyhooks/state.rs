//! Guarded persistent skyhook lifecycle; callers own transactions and parent locks.
use crate::{Executor,Error};
use super::SkyhookRow;
macro_rules! columns { () => { "item_id, silo_id, system_id, planet_id, corporation_id, alliance_id, take_acl, active, state, revision, content_version, definitions_version, settled_at, deployed_at, activation_at, reinforced_until, repair_at, window_start, window_end, window_generation, window_announced, window_open, link_character, link_ship, link_started, link_complete, link_alerts, shield, armor, hull, silo_shield, x, y, z" }; }
pub async fn read(ex:&(impl Executor+?Sized),item:i64)->Result<Option<SkyhookRow>,Error> {
    Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.skyhooks WHERE item_id=$1"),&[&item]).await?.as_ref().map(SkyhookRow::from_row))
}
pub async fn lock(ex:&(impl Executor+?Sized),item:i64)->Result<Option<SkyhookRow>,Error> {
    Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.skyhooks WHERE item_id=$1 FOR UPDATE"),&[&item]).await?.as_ref().map(SkyhookRow::from_row))
}
pub async fn list(ex:&(impl Executor+?Sized),system:Option<i64>,corporation:Option<i64>)->Result<Vec<SkyhookRow>,Error> {
    Ok(ex.query(concat!("SELECT ",columns!()," FROM game.skyhooks WHERE ($1::bigint IS NULL OR system_id=$1) AND ($2::bigint IS NULL OR corporation_id=$2) ORDER BY item_id"),&[&system,&corporation]).await?.iter().map(SkyhookRow::from_row).collect())
}
pub async fn insert(ex:&(impl Executor+?Sized),r:&SkyhookRow)->Result<(),Error> {
    ex.execute("INSERT INTO game.skyhooks (item_id, silo_id, system_id, planet_id, corporation_id, alliance_id, take_acl, active, state, revision, content_version, definitions_version, settled_at, deployed_at, activation_at, reinforced_until, window_start, window_end, window_generation, window_announced, window_open, link_character, link_ship, link_started, link_complete, shield, armor, hull, silo_shield, x, y, z, repair_at, link_alerts) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30,$31,$32,$33,$34)",&[&r.item_id, &r.silo_id, &r.system_id, &r.planet_id, &r.corporation_id, &r.alliance_id, &r.take_acl, &r.active, &r.state, &r.revision, &r.content_version, &r.definitions_version, &r.settled_at, &r.deployed_at, &r.activation_at, &r.reinforced_until, &r.window_start, &r.window_end, &r.window_generation, &r.window_announced, &r.window_open, &r.link_character, &r.link_ship, &r.link_started, &r.link_complete, &r.shield, &r.armor, &r.hull, &r.silo_shield, &r.x, &r.y, &r.z,&r.repair_at,&r.link_alerts]).await?;
    ex.execute("INSERT INTO game.skyhook_settings(item_id) VALUES ($1)",&[&r.item_id]).await?;
    Ok(())
}
pub async fn save(ex:&(impl Executor+?Sized),before:&SkyhookRow,r:&SkyhookRow)->Result<bool,Error> {
    Ok(ex.execute("UPDATE game.skyhooks SET silo_id=$2, system_id=$3, planet_id=$4, corporation_id=$5, alliance_id=$6, take_acl=$7, active=$8, state=$9, content_version=$11, definitions_version=$12, settled_at=$13, deployed_at=$14, activation_at=$15, reinforced_until=$16, window_start=$17, window_end=$18, window_generation=$19, window_announced=$20, window_open=$21, link_character=$22, link_ship=$23, link_started=$24, link_complete=$25, shield=$26, armor=$27, hull=$28, silo_shield=$29, x=$30, y=$31, z=$32, repair_at=$33, link_alerts=$34, revision=revision+1 WHERE item_id=$1 AND revision=$10",&[&r.item_id, &r.silo_id, &r.system_id, &r.planet_id, &r.corporation_id, &r.alliance_id, &r.take_acl, &r.active, &r.state, &before.revision, &r.content_version, &r.definitions_version, &r.settled_at, &r.deployed_at, &r.activation_at, &r.reinforced_until, &r.window_start, &r.window_end, &r.window_generation, &r.window_announced, &r.window_open, &r.link_character, &r.link_ship, &r.link_started, &r.link_complete, &r.shield, &r.armor, &r.hull, &r.silo_shield, &r.x, &r.y, &r.z,&r.repair_at,&r.link_alerts]).await? == 1)
}
pub async fn custody(ex:&(impl Executor+?Sized),ids:&[i64])->Result<bool,Error> {
    Ok(ex.query_opt("SELECT item_id FROM game.skyhooks WHERE item_id=ANY($1) OR silo_id=ANY($1) LIMIT 1",&[&ids]).await?.is_some())
}
pub async fn cancel_jobs(ex:&(impl Executor+?Sized),item:i64)->Result<(),Error> {
    ex.execute("DELETE FROM game.jobs WHERE kind='skyhook.deadline' AND payload::jsonb->>'item'=$1",&[&item.to_string()]).await?;
    Ok(())
}
pub async fn checkpoint_repair(ex:&(impl Executor+?Sized),item:i64,revision:i64,repair_at:i64)->Result<bool,Error> {
    Ok(ex.execute("UPDATE game.skyhooks SET repair_at=$3 WHERE item_id=$1 AND revision=$2 AND repair_at IS NOT NULL AND reinforced_until IS NULL",&[&item,&revision,&repair_at]).await?==1)
}
