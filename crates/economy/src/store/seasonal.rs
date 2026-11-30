//! Atomic daily and retroactive seasonal rewards for the login reward client.
//! Account grade is locked before claim history and exact token grants; dispatch stays upper.
use super::StoreNotices;
use infinity_service::call::{db_err, CallError};
use infinity_storage::Executor;
use marshal::Value;

pub async fn claim_in<O: StoreNotices>(tx: &(impl Executor + ?Sized), outbox: &mut O, data: &(i32, Vec<(i32, i64)>, Vec<(i32, i64)>, bool), user: i64, sender: O::Sender, now: i64) -> Result<bool, CallError> {
    let (campaign, alpha, omega, retro) = &*data;
    let authority = infinity_storage::dao::accounts::subscriptions::lock(tx, user).await.map_err(db_err)?;
    let grade = infinity_service::subscriptions::effective_grade(&authority, now);
    let (claimed, today) = infinity_storage::dao::store::rewards::claims(tx, user, *campaign).await.map_err(db_err)?;
    let history = infinity_storage::dao::store::rewards::history(tx, user, *campaign).await.map_err(db_err)?;
    let mut changed = false;
    if *retro && grade == infinity_service::subscriptions::OMEGA {
        for (day, row) in history.iter().enumerate() {
            if row.clone_grade != i32::from(infinity_service::subscriptions::ALPHA) { continue; }
            let &(type_id, quantity) = omega.get(day).ok_or_else(|| db_err(anyhow::anyhow!("seasonal history exceeds campaign rewards")))?;
            let quantity = i32::try_from(quantity).map_err(db_err)?;
            if !infinity_storage::dao::store::rewards::mark_omega(tx, user, *campaign, row.ordinal).await.map_err(db_err)? {
                return Err(db_err(anyhow::anyhow!("seasonal history changed during settlement")));
            }
            infinity_storage::dao::store::purchases::grant(tx, user, type_id, i64::from(quantity), "UI/LoginRewards/WindowCaption", now).await.map_err(db_err)?;
            infinity_storage::dao::store::rewards::audit_retro(tx, user, *campaign, row.ordinal, type_id, quantity, now).await.map_err(db_err)?;
            changed = true;
        }
    }
    let total = alpha.len().min(omega.len());
    if !today && (claimed as usize) < total {
        let day = claimed as usize;
        if infinity_storage::dao::store::rewards::claim(tx, user, *campaign, i32::from(grade)).await.map_err(db_err)? != 1 {
            return Err(db_err(anyhow::anyhow!("seasonal claim was not inserted")));
        }
        for &(type_id, quantity) in std::iter::once(&alpha[day]).chain((grade == infinity_service::subscriptions::OMEGA).then_some(&omega[day])) {
            infinity_storage::dao::store::purchases::grant(tx, user, type_id, quantity, "UI/LoginRewards/WindowCaption", now).await.map_err(db_err)?;
        }
        changed = true;
    }
    if changed { outbox.redeeming_sender(sender); }
    Ok(changed)
}

/// Read-only campaign state; claiming requires the captured-sender operation above.
pub async fn read(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, user: i64, method: &str) -> infinity_service::call::CallResult {
    let Some(data) = sde.store.campaign() else {
        return Ok(match method {
            "get_active_campaign" => Value::tuple([Value::None, Value::None, Value::None, Value::None]),
            "get_claim_history" => Value::Dict(vec![]),
            _ => Value::Bool(false),
        });
    };
    let campaign = data.id;
    let total = data.alpha.len().min(data.omega.len()) as i64;
    match method {
        // (campaignID, end date ordinal, daily turnover, rewards remaining). The campaign stays
        // open until every reward is claimed: it ends the day after the last one would be.
        "get_active_campaign" => {
            let (claimed, _) = infinity_storage::dao::store::rewards::claims(ex, user, campaign).await.map_err(db_err)?;
            let remaining = total - claimed;
            let today_ordinal = infinity_storage::dao::store::rewards::today_ordinal(ex).await.map_err(db_err)?;
            let end = today_ordinal as i64 + remaining + 1;
            Ok(Value::tuple([Value::Int(campaign as i64), Value::Int(end), Value::str(&infinity_config::game().store.daily_turnover_utc), Value::Int(remaining)]))
        }
        // {date ordinal: clone grade}
        "get_claim_history" => {
            let rows = infinity_storage::dao::store::rewards::history(ex, user, campaign).await.map_err(db_err)?;
            Ok(Value::Dict(rows.iter().map(|r| (Value::Int(r.ordinal as i64), Value::Int(r.clone_grade as i64))).collect()))
        }
        _ => Ok(Value::None),
    }
}
