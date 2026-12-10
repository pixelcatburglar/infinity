//! NPC standings and loyalty points (standingMgr, LPSvc, LPStoreMgr;
//! eve/client/script/ui/services/standingsvc.py, eve/common/script/util/standingUtil.py,
//! station/loyaltyPointStore).
//!
//! Standings (game.standings) are what NPC agents, corporations and factions think of a
//! character, from -10 to +10. Every production change goes through the shared
//! `infinity_social::standings::mutation::apply_tx` writer, which validates the range, locks the character,
//! journals each change to game.standing_history and queues `OnStandingSet`
//! inside the caller's transaction, so value, history and notification commit
//! or roll back together. `standingMgr.GetStandingTransactions` serves that
//! journal; `infinity_social::standings::gm` applies it for bulk GM raises. Completing
//! an agent's mission raises the agent's, its corporation's and its faction's;
//! declining or quitting one costs a little with the agent and its corporation.
//! Gains and losses move a standing part of the way to +10 or -10, so they
//! shrink as it approaches the limit. Agents above level 1 need an effective
//! standing (the best of the three after the `bonuses` skill adjustment, unless
//! any is -2 or worse) of 1, 3, 5 or 7.
//! Mission gain and decline rates are operator-configured.
//! Corporation totals and their composition are read on request from current members
//! under the generation-pinned corporation_standings Lua/JSON policy; no cached
//! snapshot delays departures or membership-age eligibility.
//!
//! Loyalty balances use game.lp_balances for both characters and corporations. Imported
//! game.lp_offers are authoritative; only a globally empty catalogue uses synthesized
//! faction offers derived from retail prices. Analysis Kredits cannot be spent.
//! Positive natural character mission LP rewards journal LoyaltyPointsEarned with the balance
//! mutation, using transactional organization/ship data; corporate LP and other reasons are excluded.
//! `infinity_social::standings::loyalty` owns the GM administration path used by the slash
//! commands: absolute sets compare-and-set the observed balance, corporation writes
//! re-check membership under the organization locks, and neither journals an earning.


#[cfg(all(test, feature = "tests-social"))]
use infinity_social::standings::lp_balance;
#[cfg(all(test, feature = "tests-social"))]
use infinity_social::standings::{change_lp, LoyaltyMutation};
#[cfg(all(test, feature = "tests-social"))]
use crate::db::outbox::Outbox;
#[cfg(all(test, feature = "tests-social"))]
use infinity_service::facts::{FactContext, FactOrigin, LoyaltyReason};
use infinity_service::call::{Call, CallResult};
use crate::client::Client;
#[cfg(all(test, feature = "tests-social"))]
use {crate::{db::Db, lua::events::GameEvent}, infinity_service::call::CallError, infinity_social::standings::add_lp};
mod lp_store_mgr;
pub(crate) mod gm;
pub(crate) mod loyalty;
#[cfg(all(test, feature = "tests-social"))]
#[path = "mutation/tests.rs"]
mod mutation_tests;


pub fn initialize(sde: &infinity_sde::Sde) {
    if sde.lp_offers.is_empty() {
        tracing::warn!(target: "infinity_server::services::standings", "LP offer catalogue is empty; using synthetic retail-derived offers");
    }
}

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "standingMgr" => {
            let pin = match crate::lua::content_policy("corporation_standings") {
                Ok(pin) => pin,
                Err(error) => return Some(Err(error)),
            };
            let Some(policy) = pin.corporation_standings() else {
                return Some(Err(infinity_service::call::db_err(anyhow::anyhow!("invalid corporation standings policy domain"))));
            };
            infinity_social::standings::standing_mgr::dispatch(&c.db, &c.sde, c.session.int("charid").unwrap_or(0), policy, infinity_core::time::filetime_now(), call).await
        },
        "LPSvc" => infinity_social::standings::lp_svc::dispatch(&c.db, c.session.int("charid").unwrap_or(0), call).await,
        "LPStoreMgr" => lp_store_mgr::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-social"))]
mod tests;
#[cfg(all(test, feature = "tests-social"))]
mod corporation_tests;
