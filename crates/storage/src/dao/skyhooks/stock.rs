//! Nonnegative secure/surplus stock in game.skyhook_reagents.
//! Parent skyhook locks serialize settlement, extraction and theft.
use crate::{Executor,Error};
use super::StockRow;
pub async fn stocks(ex:&(impl Executor+?Sized),item:i64)->Result<Vec<StockRow>,Error> {
    Ok(ex.query("SELECT item_id,type_id,secure,surplus,phase,split_phase,credit_num,credit_den,secure_credit_num,secure_credit_den FROM game.skyhook_reagents WHERE item_id=$1 ORDER BY type_id",&[&item]).await?.iter().map(StockRow::from_row).collect())
}
pub async fn save_stock(ex:&(impl Executor+?Sized),r:&StockRow)->Result<(),Error> {
    ex.execute("INSERT INTO game.skyhook_reagents(item_id,type_id,secure,surplus,phase,split_phase,credit_num,credit_den,secure_credit_num,secure_credit_den) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT(item_id,type_id) DO UPDATE SET secure=$3,surplus=$4,phase=$5,split_phase=$6,credit_num=$7,credit_den=$8,secure_credit_num=$9,secure_credit_den=$10",&[&r.item_id,&r.type_id,&r.secure,&r.surplus,&r.phase,&r.split_phase,&r.credit_num,&r.credit_den,&r.secure_credit_num,&r.secure_credit_den]).await?;
    Ok(())
}
