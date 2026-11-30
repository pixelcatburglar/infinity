//! userSvc redeem queue for eve/client/script/ui/services/redeemsvc.py.
//! Uses game redeem tokens, characters, items and SDE types and stations. Invalid
//! tokens remain queued; database write failures roll back the entire claim.
//! Licenses and ISK rewards are not supported.
//! Wire token and `itemsCreated` quantities are projected to the client display
//! limit; stored token and item quantities stay exact.
use super::*;
use infinity_economy::store::redeeming::{token_ids, claim_in_transaction};
/// ClaimRedeemTokens(tokens, charID, useHomeStation=False).
async fn claim_tokens(c: &mut Client, call: &Call<'_>) -> CallResult {
    let ids = token_ids(call.args.first());
    let char_id = call.args.get(1).and_then(|v| v.as_int()).or_else(|| c.session.int("charid")).unwrap_or(0);
    let home = call.kwargs.get("useHomeStation").or_else(|| call.args.get(2)).and_then(|v| v.as_int()).unwrap_or(0) != 0;
    let user = c.login.user_id;
    let selected = c.session.int("charid") == Some(char_id);
    let current_station = c.session.int("stationid");
    let db = c.db.clone();
    let sde = c.sde.clone();
    let ids: std::sync::Arc<[i64]> = ids.into();
    db.transaction(
        |tx, outbox| {
            let ids = ids.clone();
            let sde = sde.clone();
            Box::pin(async move { claim_in_transaction(tx, outbox, &sde, user, char_id, &ids, home, selected, current_station).await })
        },
        |value, outbox| async move { crate::db::outbox::dispatch_client(value, outbox, c) },
    ).await
}


pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    Some(match (call.service, call.method) {
        ("userSvc", "GetRedeemTokens") => infinity_economy::store::redeeming::tokens(&c.db, c.login.user_id).await,
        ("userSvc", "ClaimRedeemTokens") => claim_tokens(c, call).await,
        ("userSvc", "TrashRedeemTokens") => {
            let ids = token_ids(call.args.first());
            match infinity_storage::dao::store::purchases::trash(&c.db, c.login.user_id, &ids).await {
                Ok(_) => Ok(Value::None),
                Err(e) => Err(db_err(e)),
            }
        }

        _ => return None,
    })
}

#[cfg(all(test, feature = "tests-economy"))] mod tests;
