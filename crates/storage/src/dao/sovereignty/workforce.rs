//! Workforce configuration and committed routing in game.sov_workforce.
//! All locking, authority, graph traversal and notifications belong to services.
use crate::Executor;
#[derive(Clone, Debug)]
pub struct Row {
    pub hub: i64, pub epoch: i64, pub mode: String, pub sources: Vec<i64>,
    pub destination: Option<i64>, pub amount: i64, pub state: String, pub route: Vec<i64>,
}
impl Row {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { hub:r.get("hub"), epoch:r.get("epoch"), mode:r.get("mode"), sources:r.get("sources"), destination:r.get("destination"), amount:r.get("amount"), state:r.get("state"), route:r.get("route") }
    }
}
pub async fn list(ex: &(impl Executor + ?Sized), hubs: &[i64]) -> Result<Vec<Row>, crate::Error> {
    Ok(ex.query("SELECT hub,epoch,mode,sources,destination,amount,state,route FROM game.sov_workforce WHERE hub=ANY($1) ORDER BY hub", &[&hubs]).await?.iter().map(Row::from_row).collect())
}
pub async fn save(ex: &(impl Executor + ?Sized), row: &Row) -> Result<(), crate::Error> {
    ex.execute("INSERT INTO game.sov_workforce(hub,epoch,mode,sources,destination,amount,state,route) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(hub) DO UPDATE SET epoch=EXCLUDED.epoch,mode=EXCLUDED.mode,sources=EXCLUDED.sources,destination=EXCLUDED.destination,amount=EXCLUDED.amount,state=EXCLUDED.state,route=EXCLUDED.route", &[&row.hub,&row.epoch,&row.mode,&row.sources,&row.destination,&row.amount,&row.state,&row.route]).await?;
    Ok(())
}
pub struct NoticeOwner { pub corporation: Option<i64>, pub alliance: Option<i64> }
impl NoticeOwner {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { corporation: row.get("corporation"), alliance: row.get("alliance") }
    }
}
/// Resolve present authority, or the transition's old authority after Hub loss.
pub async fn notice_owners(ex: &(impl Executor + ?Sized), hub: i64, system: i64) -> Result<Vec<NoticeOwner>, crate::Error> {
    Ok(ex.query("SELECT claim_corporation_id AS corporation,alliance_id AS alliance FROM game.sov_systems WHERE system_id=$2 AND hub_item_id=$1 AND alliance_id IS NOT NULL UNION ALL SELECT old_corporation_id AS corporation,old_alliance_id AS alliance FROM (SELECT old_corporation_id,old_alliance_id FROM game.sov_history WHERE hub_item_id=$1 AND system_id=$2 ORDER BY history_id DESC LIMIT 1) h WHERE NOT EXISTS(SELECT 1 FROM game.sov_systems WHERE system_id=$2 AND hub_item_id=$1 AND alliance_id IS NOT NULL)", &[&hub,&system]).await?.iter().map(NoticeOwner::from_row).collect())
}
