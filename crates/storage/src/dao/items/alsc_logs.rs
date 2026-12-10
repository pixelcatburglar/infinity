//! Audit-log secure container history and guarded child flag transitions.
//! Mirrors AuditLogSecureContainerLogViewer.py; owns game.alsc_logs statements.
//! Services supply policy, timestamps, transactions and wire encoding.
use crate::{Executor, Error};
use tokio_postgres::Row;

pub struct Entry {
    pub log_id: i64, pub log_date: i64, pub inventory_mgr_location_id: i64,
    pub location_id: i64, pub flag_id: i32, pub actor_id: i64,
    pub action_id: i32, pub status: i32, pub arg1: i64, pub arg2: i64,
}
impl Entry {
    fn from_row(r: &Row) -> Self {
        Self { log_id: r.get("log_id"), log_date: r.get("log_date"), inventory_mgr_location_id: r.get("inventory_mgr_location_id"),
            location_id: r.get("location_id"), flag_id: r.get("flag_id"), actor_id: r.get("actor_id"),
            action_id: r.get("action_id"), status: r.get("status"), arg1: r.get("arg1"), arg2: r.get("arg2") }
    }
}
pub async fn insert(ex: &(impl Executor + ?Sized), container: i64, entry: &Entry) -> Result<(), Error> {
    ex.execute("INSERT INTO game.alsc_logs(container_id,log_date,inventory_mgr_location_id,location_id,flag_id,actor_id,action_id,status,arg1,arg2) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)", &[&container,&entry.log_date,&entry.inventory_mgr_location_id,&entry.location_id,&entry.flag_id,&entry.actor_id,&entry.action_id,&entry.status,&entry.arg1,&entry.arg2]).await?;
    Ok(())
}
pub async fn page(ex: &(impl Executor + ?Sized), container: i64, date: Option<i64>, id: Option<i64>, forward: bool) -> Result<Vec<Entry>, Error> {
    let sql = if forward {
        "SELECT * FROM game.alsc_logs WHERE container_id=$1 AND (($2::bigint IS NULL AND ($3::bigint IS NULL OR log_id>$3)) OR ($2::bigint IS NOT NULL AND (log_date,log_id)>($2,COALESCE($3,0)))) ORDER BY log_date,log_id LIMIT 50"
    } else {
        "SELECT * FROM game.alsc_logs WHERE container_id=$1 AND (($2::bigint IS NULL AND ($3::bigint IS NULL OR log_id<$3)) OR ($2::bigint IS NOT NULL AND (log_date,log_id)<($2,COALESCE($3,9223372036854775807)))) ORDER BY log_date DESC,log_id DESC LIMIT 50"
    };
    Ok(ex.query(sql, &[&container,&date,&id]).await?.iter().map(Entry::from_row).collect())
}
pub async fn set_flag(ex: &(impl Executor + ?Sized), item: &super::loading::Item, container: i64, new_flag: i32) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.items SET flag_id=$4 WHERE item_id=$1 AND location_id=$2 AND flag_id=$3 AND owner_id=$5 AND quantity=$6 AND singleton=$7 AND jump_clone_id IS NULL", &[&item.item_id,&container,&item.flag_id,&new_flag,&item.owner_id,&item.quantity,&item.singleton]).await? == 1)
}
pub async fn nonempty(ex: &(impl Executor + ?Sized), item: i64) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT 1 FROM game.items WHERE location_id=$1 LIMIT 1", &[&item]).await?.is_some())
}
