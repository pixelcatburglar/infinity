//! LP-store transport and real client dispatch. Catalogue, authority and settlement live in social.
use infinity_social::standings::lp_store_mgr::{self, offers, wire};
use infinity_service::{call::{Call, CallResult}, identity::Identity};
use crate::{client::Client, db::outbox::{dispatch_client, Outbox}};
use marshal::Value;

async fn take_offer(c: &mut Client, corp: i64, offer_id: i64, count: i64, corporation: bool) -> CallResult {
    let db = c.db.clone();
    let sde = c.sde.clone();
    let identity = Identity::from_session(&c.session);
    let key = c.session.int("corpAccountKey");
    lp_store_mgr::take_offer(&db, &sde, identity, key, corp, offer_id, count, corporation,
        |value, outbox: Outbox| std::future::ready(dispatch_client(value, outbox, c))).await
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int()).unwrap_or(0);
    Some(match call.method {
        "GetAvailableOffersFromCorp" => Ok(Value::list(offers(&c.sde, int(0)).iter().map(wire))),
        "TakeOfferForCharacter" => take_offer(c, int(0), int(1), call.args.get(2).and_then(|v| v.as_int()).unwrap_or(1), false).await,
        "TakeOfferForCorporation" => take_offer(c, int(0), int(1), call.args.get(2).and_then(|v| v.as_int()).unwrap_or(1), true).await,
        _ => return None,
    })
}

#[cfg(all(test, feature = "tests-social"))]
#[path = "lp_store_mgr/tests/database.rs"]
mod database_tests;
