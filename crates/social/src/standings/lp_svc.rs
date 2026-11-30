//! LPSvc mirrors `eve/client/script/ui/shared/neocom/wallet/loyaltyPointsWalletSvc.py`.
//! Character and corporation balances use `game.lp_balances`, keyed by owner and issuer;
//! this service lists balances only and does not settle offers or Analysis Kredits.
use infinity_service::call::{db_err, Call, CallResult};
use infinity_storage::Executor;
use marshal::Value;

pub async fn dispatch(db: &(impl Executor + ?Sized), me: i64, call: &Call<'_>) -> Option<CallResult> {
    let owner = match call.method {
        "GetAllMyCharacterWalletLPBalances" => me,
        "GetAllMyCorporationWalletLPBalances" => match infinity_service::corporation::membership(db, me).await {
            Ok((corp, _)) => corp,
            Err(e) => return Some(Err(e)),
        },
        _ => return None,
    };
    Some(match infinity_storage::dao::wallets::loyalty::list(db, owner).await {
        Ok(rows) => Ok(Value::list(rows.iter().map(|r| Value::tuple([Value::Int(r.corp_id), Value::Int(r.amount)])))),
        Err(e) => Err(db_err(e)),
    })
}
