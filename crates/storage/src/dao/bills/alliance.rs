//! Alliance maintenance periods in the existing bills ledger. A period is unique
//! regardless of status; paid rows remain the durable anchor after a restart.
use crate::Executor;
use crate::Error;
use infinity_core::isk::IskAmount;
use super::Bill;
use infinity_core::consts::{BILL_TYPE_ALLIANCE_MAINTENANCE, BILL_STATUS_UNPAID};

pub struct ActiveAlliance { pub id: i64 }
impl ActiveAlliance {
    fn from_row(row: &tokio_postgres::Row) -> Self { Self { id: row.get("alliance_id") } }
}
pub async fn active(ex: &(impl Executor + ?Sized)) -> Result<Vec<ActiveAlliance>, Error> {
    Ok(ex.query("SELECT alliance_id FROM game.alliances WHERE NOT deleted ORDER BY alliance_id", &[]).await?
        .iter().map(ActiveAlliance::from_row).collect())
}

pub async fn latest(ex: &(impl Executor + ?Sized), alliance: i64) -> Result<Option<Bill>, Error> {
    ex.query_opt(&format!("{} WHERE bill_type=$1 AND debtor_id=$2 AND period_start IS NOT NULL ORDER BY period_start DESC LIMIT 1", super::BILL_SELECT), &[&BILL_TYPE_ALLIANCE_MAINTENANCE, &alliance]).await?
        .map(|row| Bill::from_row(&row)).transpose()
}

pub async fn issue(ex: &(impl Executor + ?Sized), alliance: i64, creditor: i64, amount: IskAmount, start: i64, end: i64, due: i64, now: i64) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.bills (bill_type,debtor_id,creditor_id,amount,due,external_id,status,created,period_start,period_end) VALUES ($1,$2,$9,$3::text::numeric,$4,$2,$5,$6,$7,$8) ON CONFLICT DO NOTHING", &[&BILL_TYPE_ALLIANCE_MAINTENANCE,&alliance,&amount.decimal(),&due,&BILL_STATUS_UNPAID,&now,&start,&end,&creditor]).await? == 1)
}

pub async fn begin_close(ex: &(impl Executor + ?Sized), alliance: i64, bill: i64, now: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.alliances a SET closing=true WHERE a.alliance_id=$1 AND NOT a.deleted AND EXISTS (SELECT 1 FROM game.bills b WHERE b.bill_id=$2 AND b.debtor_id=a.alliance_id AND b.bill_type=$3 AND b.status=$4 AND b.due<=$5)", &[&alliance,&bill,&BILL_TYPE_ALLIANCE_MAINTENANCE,&BILL_STATUS_UNPAID,&now]).await? == 1)
}

pub async fn closing(ex: &(impl Executor + ?Sized), alliance: i64) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT alliance_id FROM game.alliances WHERE alliance_id=$1 AND closing AND NOT deleted", &[&alliance]).await?.is_some())
}

pub async fn cancel(ex: &(impl Executor + ?Sized), alliance: i64, now: i64) -> Result<(), Error> {
    ex.execute("UPDATE game.bills SET status=$2,settled_at=$3 WHERE debtor_id=$1 AND status=$4", &[&alliance,&infinity_core::consts::BILL_STATUS_CANCELLED,&now,&BILL_STATUS_UNPAID]).await?;
    ex.execute("DELETE FROM game.bill_autopay WHERE owner_id=$1", &[&alliance]).await?;
    Ok(())
}
