//! storeManager catalogue and purchases for vgs/client/vgsClient.py.
//! Uses SDE types and retail prices, `game.accounts`, `game.store_purchases` and
//! `game.redeem_tokens`; live catalogue data is unavailable. Account PLEX is exact
//! up to 36 digits in storage, with the client-facing i64 projection clamped by the
//! DAO. Balance notifications include `userid`; clients cannot display oversized
//! balances exactly. Crates are listed, sold and reported purchasable only when
//! their shared catalogue definition supports sale; opening is not implemented.
//! External pre-payment period purchase marking is unsupported and refused.
//! `get_products`/`get_offers` quantities are projected to the client display
//! limit; offer and purchase quantities stay exact.
use super::*;
use infinity_economy::store::{catalogue::{self, catalogue, category_json, product_json, offer_json, PERIOD_DAY}, purchasing};
/// buy_offer(offer_id, currency, qty, from_character_id=, to_character_id=, ...) -> success
async fn buy_offer(c: &mut Client, call: &Call<'_>) -> CallResult {
    let gift_to = match call.kwargs.get("to_character_id") {
        None | Some(Value::None) => None,
        Some(Value::Int(id)) if *id > 0 => Some(*id),
        _ => return Ok(Value::Bool(false)),
    };
    let Some((purchase, offer_id, qty)) = catalogue::paid_quote(&c.sde, &c.cfg.server.boot_region, call)? else { return Ok(Value::Bool(false)) };
    let payer = c.login.user_id;
    let now = filetime_now();
    let selected = c.session.int("charid");
    let audience = match selected {
        Some(character_id) if c.world.is_online(character_id) => infinity_economy::plex_vault::VaultAudience::Account,
        character_id => infinity_economy::plex_vault::VaultAudience::UnpublishedCaller { character_id },
    };
    let _lock = infinity_economy::market::lock().await;
    let db = c.db.clone();
    let result = db.transaction(
        move |tx, outbox| {
            let purchase = purchase;
            Box::pin(async move { purchasing::purchase(tx, outbox, payer, gift_to, &purchase, now, audience).await })
        },
        |value, outbox| async move { crate::db::outbox::dispatch_client(value, outbox, c) },
    ).await?;
    if result {
        info!(target: "infinity_server::services::store::store_manager", user = payer, offer_id, quantity = qty, "store purchase");
    }
    Ok(Value::Bool(result))
}

/// free_to_get(offer_id, is_game_time=, store_id=): the daily gift.
async fn free_to_get(c: &mut Client, call: &Call<'_>) -> CallResult {
    let offer_id = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
    let granted = catalogue::free_to_get(&c.db, &c.sde, &c.cfg.server.boot_region, c.login.user_id, offer_id).await?;
    if granted { c.notify("OnRedeemingQueueUpdated", vec![]); }
    Ok(Value::Bool(granted))
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    Some(match (call.service, call.method) {
        ("storeManager", "get_categories") => catalogue(&c.sde, &c.cfg.server.boot_region).map(|cat| Value::list(cat.categories.iter().map(category_json))),
        ("storeManager", "get_products") => catalogue(&c.sde, &c.cfg.server.boot_region).map(|cat| Value::list(cat.offers.iter().map(product_json))),
        ("storeManager", "get_offers") => match (catalogue(&c.sde, &c.cfg.server.boot_region), catalogue::claimed_daily_gift(&c.db, c.login.user_id).await) {
            (Ok(cat), Ok(claimed)) => Ok(Value::list(cat.offers.iter().map(|o| offer_json(o, !(o.daily && claimed))))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        ("storeManager", "get_offer_states") => match (catalogue(&c.sde, &c.cfg.server.boot_region), catalogue::claimed_daily_gift(&c.db, c.login.user_id).await) {
            (Ok(cat), Ok(claimed)) => Ok(Value::list(cat.offers.iter().map(|o| {
                let mut state = vec![("offerId", Value::Int(o.id)), ("canPurchase", Value::Bool(!(o.daily && claimed)))];
                if o.daily {
                    state.extend([("periodPurchase", Value::Int(PERIOD_DAY)), ("isPeriodReward", Value::Bool(true))]);
                }
                Value::dict(state)
            }))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        ("storeManager", "get_offer_groups") => Ok(Value::list([])),
        ("storeManager", "buy_offer") => buy_offer(c, call).await,
        ("storeManager", "free_to_get") => free_to_get(c, call).await,
        ("storeManager", "can_purchase_offer") | ("storeManager", "is_offer_purchasable") => async {
            let id = call.args.first().or_else(|| call.kwargs.get("offer_id"));
            let offer_id = id.and_then(|v| v.as_int().or_else(|| {
                v.as_text().and_then(|s| s.strip_prefix("VEVC-").and_then(|s| s.parse::<i64>().ok()))
            }));
            let can_purchase = catalogue::can_purchase(&c.db, &c.sde, &c.cfg.server.boot_region, c.login.user_id, offer_id).await?;
            Ok(if call.method == "can_purchase_offer" {
                Value::dict([("canPurchase", Value::Bool(can_purchase))])
            } else {
                Value::Bool(can_purchase)
            })
        }.await,
        ("storeManager", "set_offer_purchased") => Err(infinity_service::call::notify_error(messages::store::EXTERNAL_PAYMENT_UNSUPPORTED)),

        _ => return None,
    })
}

#[cfg(all(test, feature = "tests-economy"))] mod tests;

