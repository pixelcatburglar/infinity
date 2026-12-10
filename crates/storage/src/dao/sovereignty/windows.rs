//! Immutable daily vulnerability snapshots and their small engagement state.
//! Window bounds/ADM/capital/versions never update; only open/overtime/recovered
//! state follows the existing capture checkpoint transaction.
use crate::Executor;
#[derive(Clone, Debug, PartialEq)]
pub struct WindowRow {
    pub system_id: i64, pub ownership_epoch: i64, pub day: i64, pub frozen_at: i64,
    pub starts_at: i64, pub ends_at: i64, pub prime_hour: i64, pub capital: bool,
    pub adm: f64, pub content_version: String, pub index_version: String, pub state: i64,
}
const COLS: &str = "system_id,ownership_epoch,day,frozen_at,starts_at,ends_at,prime_hour,capital,adm,content_version,index_version,state";
impl WindowRow {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { system_id:r.get("system_id"), ownership_epoch:r.get("ownership_epoch"), day:r.get("day"), frozen_at:r.get("frozen_at"), starts_at:r.get("starts_at"), ends_at:r.get("ends_at"), prime_hour:r.get("prime_hour"), capital:r.get("capital"), adm:r.get("adm"), content_version:r.get("content_version"), index_version:r.get("index_version"), state:r.get("state") }
    }
}
pub async fn read(ex: &(impl Executor + ?Sized), system: i64, epoch: i64, since: i64) -> Result<Vec<WindowRow>, crate::Error> {
    Ok(ex.query(&format!("SELECT {COLS} FROM game.sov_windows WHERE system_id=$1 AND ownership_epoch=$2 AND (ends_at >= $3 OR state=1) ORDER BY day"), &[&system,&epoch,&since]).await?.iter().map(WindowRow::from_row).collect())
}
pub async fn insert(ex: &(impl Executor + ?Sized), row: &WindowRow) -> Result<bool, crate::Error> {
    Ok(ex.execute("INSERT INTO game.sov_windows (system_id,ownership_epoch,day,frozen_at,starts_at,ends_at,prime_hour,capital,adm,content_version,index_version,state) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,0) ON CONFLICT (system_id,ownership_epoch,day) DO NOTHING", &[&row.system_id,&row.ownership_epoch,&row.day,&row.frozen_at,&row.starts_at,&row.ends_at,&row.prime_hour,&row.capital,&row.adm,&row.content_version,&row.index_version]).await? == 1)
}
/// The caller has locked the source system and verified its capture checkpoint.
pub async fn engagement(ex: &(impl Executor + ?Sized), system: i64, epoch: i64, at: i64, recovered: bool) -> Result<(), crate::Error> {
    if recovered {
        ex.execute("UPDATE game.sov_windows SET state=0 WHERE system_id=$1 AND ownership_epoch=$2 AND state=1", &[&system,&epoch]).await?;
    } else {
        ex.execute("UPDATE game.sov_windows SET state=1 WHERE system_id=$1 AND ownership_epoch=$2 AND state=0 AND day=(SELECT max(day) FROM game.sov_windows WHERE system_id=$1 AND ownership_epoch=$2 AND starts_at <= $3) AND NOT EXISTS (SELECT 1 FROM game.sov_windows w WHERE w.system_id=$1 AND w.ownership_epoch=$2 AND w.state=1)", &[&system,&epoch,&at]).await?;
    }
    Ok(())
}

pub async fn read_day(ex: &(impl Executor + ?Sized), system: i64, epoch: i64, day: i64) -> Result<Option<WindowRow>, crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_windows WHERE system_id=$1 AND ownership_epoch=$2 AND day=$3"), &[&system,&epoch,&day]).await?.map(|row| WindowRow::from_row(&row)))
}
/// A defender win closes today's immutable window without moving its bounds.
pub async fn secure_until_next_day(ex:&(impl Executor+?Sized),system:i64,epoch:i64,now:i64)->Result<(),crate::Error> {
    ex.execute("UPDATE game.sov_windows SET state=2 WHERE system_id=$1 AND ownership_epoch=$2 AND day<=$3",&[&system,&epoch,&infinity_core::time::filetime_day_start(now)]).await?;
    Ok(())
}
