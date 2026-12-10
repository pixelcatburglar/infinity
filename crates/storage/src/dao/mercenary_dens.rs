//! Durable personal mercenary den state and guarded lifecycle writes.
//! Mirrors mercenaryden owner state; game.mercenary_dens is the sole economic
//! authority. Space condition and activity instances are owned elsewhere.
use crate::{Error, Executor};
macro_rules! columns { () => { "item_id,owner_id,skyhook_id,planet_id,system_id,type_id,enabled,orphaned,reinforced,patrol_triggered,activation_at,reinforced_until,development,anarchy,anarchy_workforce_percent,development_at,anarchy_at,development_remainder,anarchy_remainder,evolution_paused_at,production_at,production_remainder,production_paused_at,production_seed,production_ordinal,infomorphs,content_version,revision" }; }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub item_id:i64, pub owner_id:i64, pub skyhook_id:i64, pub planet_id:i64, pub system_id:i64,
    pub type_id:i32, pub enabled:bool, pub orphaned:bool, pub reinforced:bool,
    /// A committed first-attack patrol response is never respawned on recovery.
    pub patrol_triggered:bool,
    pub activation_at:i64, pub reinforced_until:Option<i64>,
    pub development:i64, pub anarchy:i64,
    pub anarchy_workforce_percent:i64,
    pub development_at:i64, pub anarchy_at:i64,
    pub development_remainder:i64, pub anarchy_remainder:i64,
    pub evolution_paused_at:Option<i64>,
    pub production_at:i64, pub production_remainder:i64,
    pub production_paused_at:Option<i64>, pub production_seed:i64,
    pub production_ordinal:i64, pub infomorphs:i64,
    pub content_version:String, pub revision:i64,
}
impl Row {
    fn from_row(r:&tokio_postgres::Row)->Self {
        Self {
            item_id:r.get("item_id"),owner_id:r.get("owner_id"),skyhook_id:r.get("skyhook_id"),planet_id:r.get("planet_id"),system_id:r.get("system_id"),type_id:r.get("type_id"),
            enabled:r.get("enabled"),orphaned:r.get("orphaned"),reinforced:r.get("reinforced"),activation_at:r.get("activation_at"),reinforced_until:r.get("reinforced_until"),
            patrol_triggered:r.get("patrol_triggered"),
            development:r.get("development"),anarchy:r.get("anarchy"),development_at:r.get("development_at"),anarchy_at:r.get("anarchy_at"),development_remainder:r.get("development_remainder"),anarchy_remainder:r.get("anarchy_remainder"),evolution_paused_at:r.get("evolution_paused_at"),
            anarchy_workforce_percent:r.get("anarchy_workforce_percent"),
            production_at:r.get("production_at"),production_remainder:r.get("production_remainder"),production_paused_at:r.get("production_paused_at"),production_seed:r.get("production_seed"),production_ordinal:r.get("production_ordinal"),infomorphs:r.get("infomorphs"),content_version:r.get("content_version"),revision:r.get("revision"),
        }
    }
}
pub async fn get(ex:&(impl Executor+?Sized),item:i64)->Result<Option<Row>,Error> {
    Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.mercenary_dens WHERE item_id=$1"),&[&item]).await?.as_ref().map(Row::from_row))
}
pub async fn lock(ex:&(impl Executor+?Sized),item:i64)->Result<Option<Row>,Error> {
    Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.mercenary_dens WHERE item_id=$1 FOR UPDATE"),&[&item]).await?.as_ref().map(Row::from_row))
}
pub async fn by_skyhook(ex:&(impl Executor+?Sized),skyhook:i64)->Result<Option<Row>,Error> {
    Ok(ex.query_opt(concat!("SELECT ",columns!()," FROM game.mercenary_dens WHERE skyhook_id=$1 AND NOT orphaned"),&[&skyhook]).await?.as_ref().map(Row::from_row))
}
pub async fn list(ex:&(impl Executor+?Sized),system:Option<i64>,owner:Option<i64>)->Result<Vec<Row>,Error> {
    Ok(ex.query(concat!("SELECT ",columns!()," FROM game.mercenary_dens WHERE ($1::bigint IS NULL OR system_id=$1) AND ($2::bigint IS NULL OR owner_id=$2) ORDER BY item_id"),&[&system,&owner]).await?.iter().map(Row::from_row).collect())
}
pub async fn insert(ex:&(impl Executor+?Sized),r:&Row)->Result<bool,Error> {
    Ok(ex.execute("INSERT INTO game.mercenary_dens (item_id,owner_id,skyhook_id,planet_id,system_id,type_id,enabled,orphaned,reinforced,activation_at,reinforced_until,development,anarchy,development_at,anarchy_at,development_remainder,anarchy_remainder,evolution_paused_at,production_at,production_remainder,production_paused_at,production_seed,production_ordinal,infomorphs,content_version,revision,anarchy_workforce_percent,patrol_triggered) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28) ON CONFLICT DO NOTHING",&[&r.item_id,&r.owner_id,&r.skyhook_id,&r.planet_id,&r.system_id,&r.type_id,&r.enabled,&r.orphaned,&r.reinforced,&r.activation_at,&r.reinforced_until,&r.development,&r.anarchy,&r.development_at,&r.anarchy_at,&r.development_remainder,&r.anarchy_remainder,&r.evolution_paused_at,&r.production_at,&r.production_remainder,&r.production_paused_at,&r.production_seed,&r.production_ordinal,&r.infomorphs,&r.content_version,&r.revision,&r.anarchy_workforce_percent,&r.patrol_triggered]).await?==1)
}
pub async fn save(ex:&(impl Executor+?Sized),before:&Row,r:&Row)->Result<bool,Error> {
    Ok(ex.execute("UPDATE game.mercenary_dens SET enabled=$3,orphaned=$4,reinforced=$5,reinforced_until=$6,development=$7,anarchy=$8,development_at=$9,anarchy_at=$10,development_remainder=$11,anarchy_remainder=$12,evolution_paused_at=$13,production_at=$14,production_remainder=$15,production_paused_at=$16,production_seed=$17,production_ordinal=$18,infomorphs=$19,content_version=$20,anarchy_workforce_percent=$21,patrol_triggered=$22,revision=revision+1 WHERE item_id=$1 AND revision=$2",&[&r.item_id,&before.revision,&r.enabled,&r.orphaned,&r.reinforced,&r.reinforced_until,&r.development,&r.anarchy,&r.development_at,&r.anarchy_at,&r.development_remainder,&r.anarchy_remainder,&r.evolution_paused_at,&r.production_at,&r.production_remainder,&r.production_paused_at,&r.production_seed,&r.production_ordinal,&r.infomorphs,&r.content_version,&r.anarchy_workforce_percent,&r.patrol_triggered]).await?==1)
}
pub async fn delete(ex:&(impl Executor+?Sized),item:i64,revision:i64)->Result<bool,Error> {
    Ok(ex.execute("DELETE FROM game.mercenary_dens WHERE item_id=$1 AND revision=$2",&[&item,&revision]).await?==1)
}
pub async fn custody(ex:&(impl Executor+?Sized),ids:&[i64])->Result<bool,Error> {
    Ok(ex.query_opt("SELECT item_id FROM game.mercenary_dens WHERE item_id=ANY($1) LIMIT 1",&[&ids]).await?.is_some())
}
pub async fn in_systems(ex:&(impl Executor+?Sized),systems:&[i64])->Result<Vec<Row>,Error> {
    Ok(ex.query(concat!("SELECT ",columns!()," FROM game.mercenary_dens WHERE cardinality($1::bigint[])=0 OR system_id=ANY($1) ORDER BY item_id"),&[&systems]).await?.iter().map(Row::from_row).collect())
}
