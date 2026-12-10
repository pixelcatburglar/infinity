//! Durable Hub upgrade, fuel and allocation rows in game.sov_hub_*.
//! Pure guarded statements only; services own authorization, settlement and outbox.
//! No static definitions or client wire values are stored by this DAO.
use crate::{Executor, Error};
use tokio_postgres::Row;
pub mod sites;
#[derive(Clone, Debug)]
pub struct Infrastructure {
    pub hub: i64, pub epoch: i64, pub fuel_acl: Option<i64>, pub settled_at: i64,
    pub effects_revision: i64, pub definition_version: String, pub frozen: bool,
    pub power: i64, pub workforce: i64, pub power_allocated: i64, pub workforce_allocated: i64,
}
impl Infrastructure { fn from_row(r:&Row)->Self { Self { hub:r.get("hub_id"),epoch:r.get("epoch"),fuel_acl:r.get("fuel_acl"),settled_at:r.get("settled_at"),effects_revision:r.get("effects_revision"),definition_version:r.get("definition_version"),frozen:r.get("frozen"),power:r.get("power"),workforce:r.get("workforce"),power_allocated:r.get("power_allocated"),workforce_allocated:r.get("workforce_allocated") } } }
#[derive(Clone, Debug)]
pub struct Upgrade { pub hub:i64,pub type_id:i32,pub item:i64,pub priority:i64,pub configured_online:bool,pub power_state:i32,pub startup_paid:bool }
impl Upgrade { fn from_row(r:&Row)->Self {Self {hub:r.get("hub_id"),type_id:r.get("upgrade_type_id"),item:r.get("installation_item_id"),priority:r.get("priority"),configured_online:r.get("configured_online"),power_state:r.get("power_state"),startup_paid:r.get("startup_paid")}} }
#[derive(Clone, Debug)]
pub struct Fuel {pub hub:i64,pub type_id:i32,pub amount:i64,pub debt:i64,pub rate:i64}
impl Fuel {fn from_row(r:&Row)->Self {Self {hub:r.get("hub_id"),type_id:r.get("fuel_type_id"),amount:r.get("amount"),debt:r.get("debt"),rate:r.get("burned_per_hour")}}}
pub async fn read(ex:&(impl Executor+?Sized),hub:i64)->Result<Option<Infrastructure>,Error> {
    Ok(ex.query_opt("SELECT hub_id,epoch,fuel_acl,settled_at,effects_revision,definition_version,frozen,power,workforce,power_allocated,workforce_allocated FROM game.sov_hub_infrastructure WHERE hub_id=$1",&[&hub]).await?.as_ref().map(Infrastructure::from_row))
}
pub async fn initialize(ex:&(impl Executor+?Sized),hub:i64,epoch:i64,now:i64,version:&str)->Result<(),Error> {
    ex.execute("INSERT INTO game.sov_hub_infrastructure(hub_id,epoch,settled_at,definition_version) VALUES($1,$2,$3,$4) ON CONFLICT(hub_id) DO NOTHING",&[&hub,&epoch,&now,&version]).await?; Ok(())
}
pub async fn save(ex:&(impl Executor+?Sized),row:&Infrastructure,previous_revision:i64)->Result<bool,Error> {
    Ok(ex.execute("UPDATE game.sov_hub_infrastructure SET epoch=$2,fuel_acl=$3,settled_at=$4,effects_revision=$5,definition_version=$6,frozen=$7,power=$8,workforce=$9,power_allocated=$10,workforce_allocated=$11 WHERE hub_id=$1 AND effects_revision=$12",
        &[&row.hub,&row.epoch,&row.fuel_acl,&row.settled_at,&row.effects_revision,&row.definition_version,&row.frozen,&row.power,&row.workforce,&row.power_allocated,&row.workforce_allocated,&previous_revision]).await?==1)
}
pub async fn upgrades(ex:&(impl Executor+?Sized),hub:i64)->Result<Vec<Upgrade>,Error> {
    Ok(ex.query("SELECT hub_id,upgrade_type_id,installation_item_id,priority,configured_online,power_state,startup_paid FROM game.sov_hub_upgrades WHERE hub_id=$1 ORDER BY priority,upgrade_type_id",&[&hub]).await?.iter().map(Upgrade::from_row).collect())
}
pub async fn fuels(ex:&(impl Executor+?Sized),hub:i64)->Result<Vec<Fuel>,Error> {
    Ok(ex.query("SELECT hub_id,fuel_type_id,amount,debt,burned_per_hour FROM game.sov_hub_fuels WHERE hub_id=$1 ORDER BY fuel_type_id",&[&hub]).await?.iter().map(Fuel::from_row).collect())
}
pub async fn save_fuel(ex:&(impl Executor+?Sized),row:&Fuel)->Result<(),Error> {
    ex.execute("INSERT INTO game.sov_hub_fuels(hub_id,fuel_type_id,amount,debt,burned_per_hour) VALUES($1,$2,$3,$4,$5) ON CONFLICT(hub_id,fuel_type_id) DO UPDATE SET amount=EXCLUDED.amount,debt=EXCLUDED.debt,burned_per_hour=EXCLUDED.burned_per_hour",&[&row.hub,&row.type_id,&row.amount,&row.debt,&row.rate]).await?;Ok(())
}
pub async fn insert_upgrade(ex:&(impl Executor+?Sized),row:&Upgrade)->Result<(),Error> {
    ex.execute("INSERT INTO game.sov_hub_upgrades(hub_id,upgrade_type_id,installation_item_id,priority,configured_online,power_state,startup_paid) VALUES($1,$2,$3,$4,$5,$6,$7)",&[&row.hub,&row.type_id,&row.item,&row.priority,&row.configured_online,&row.power_state,&row.startup_paid]).await?;Ok(())
}
pub async fn save_upgrade(ex:&(impl Executor+?Sized),row:&Upgrade)->Result<(),Error> {
    ex.execute("UPDATE game.sov_hub_upgrades SET priority=$3,configured_online=$4,power_state=$5,startup_paid=$6 WHERE hub_id=$1 AND upgrade_type_id=$2 AND installation_item_id=$7",&[&row.hub,&row.type_id,&row.priority,&row.configured_online,&row.power_state,&row.startup_paid,&row.item]).await?;Ok(())
}
pub async fn remove_upgrade(ex:&(impl Executor+?Sized),hub:i64,type_id:i32,item:i64)->Result<bool,Error> {
    Ok(ex.execute("DELETE FROM game.sov_hub_upgrades WHERE hub_id=$1 AND upgrade_type_id=$2 AND installation_item_id=$3",&[&hub,&type_id,&item]).await?==1)
}
pub async fn custody(ex:&(impl Executor+?Sized),ids:&[i64])->Result<bool,Error> {
    Ok(ex.query_opt("SELECT installation_item_id FROM game.sov_hub_upgrades WHERE installation_item_id=ANY($1) UNION ALL SELECT hub_id FROM game.sov_hub_infrastructure WHERE hub_id=ANY($1) LIMIT 1",&[&ids]).await?.is_some())
}
pub async fn cancel_jobs(ex:&(impl Executor+?Sized),hub:i64)->Result<(),Error> {
    ex.execute("DELETE FROM game.jobs WHERE kind='sov-upgrade.exhaustion' AND (payload::jsonb->>'hub')::bigint=$1",&[&hub]).await?;Ok(())
}
pub async fn any(ex:&(impl Executor+?Sized),hubs:&[i64])->Result<bool,Error> {
    Ok(ex.query_opt("SELECT hub_id FROM game.sov_hub_infrastructure WHERE hub_id=ANY($1) LIMIT 1",&[&hubs]).await?.is_some())
}
pub struct ReconRow {pub type_id:i32,pub power_state:i32}
/// One MVCC statement validates source identity even when there are no upgrades.
pub async fn recon(ex:&(impl Executor+?Sized),hub:i64,epoch:i64)->Result<Option<Vec<ReconRow>>,Error> {
    let rows=ex.query("SELECT u.upgrade_type_id AS type_id,u.power_state FROM game.sov_structures t JOIN game.sov_systems s ON s.system_id=t.system_id AND s.hub_item_id=t.item_id LEFT JOIN game.sov_hub_upgrades u ON u.hub_id=t.item_id WHERE t.item_id=$1 AND s.ownership_epoch=$2 ORDER BY u.priority,u.upgrade_type_id",&[&hub,&epoch]).await?;
    if rows.is_empty(){return Ok(None);}
    Ok(Some(rows.iter().filter_map(|r|r.get::<_,Option<i32>>("type_id").map(|type_id|ReconRow{type_id,power_state:r.get("power_state")})).collect()))
}
