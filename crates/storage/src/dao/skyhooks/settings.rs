//! Orbital configuration persisted beside the locked skyhook parent.
//! No timers are resampled by a settings write.
use crate::{Executor,Error};
use super::SettingsRow;
pub async fn read(ex:&(impl Executor+?Sized),item:i64)->Result<Option<SettingsRow>,Error> {
    Ok(ex.query_opt("SELECT s.item_id,s.reinforce_hour,s.tax_corporation,s.tax_alliance,s.tax_horrible,s.tax_bad,s.tax_neutral,s.tax_good,s.tax_high,s.standing,s.allow_alliance,s.allow_standings,h.take_acl FROM game.skyhook_settings s JOIN game.skyhooks h USING(item_id) WHERE s.item_id=$1",&[&item]).await?.as_ref().map(SettingsRow::from_row))
}
pub async fn save(ex:&(impl Executor+?Sized),r:&SettingsRow)->Result<bool,Error> {
    Ok(ex.execute("UPDATE game.skyhook_settings SET reinforce_hour=$2,tax_corporation=$3,tax_alliance=$4,tax_horrible=$5,tax_bad=$6,tax_neutral=$7,tax_good=$8,tax_high=$9,standing=$10,allow_alliance=$11,allow_standings=$12 WHERE item_id=$1",&[&r.item_id,&r.reinforce_hour,&r.tax_rates[0],&r.tax_rates[1],&r.tax_rates[2],&r.tax_rates[3],&r.tax_rates[4],&r.tax_rates[5],&r.tax_rates[6],&r.standing,&r.allow_alliance,&r.allow_standings]).await?==1)
}
