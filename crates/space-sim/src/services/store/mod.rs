//! New Eden Store, PLEX vault, redeeming queue and seasonal login rewards.
//!
//! * `storeManager` (vgs/client/vgsClient.py): the catalogue as the JSON-shaped
//!   dicts vgs/common/utils.py parses. The live catalogue was server-side only, so
//!   it is rebuilt from this build's data: Serenity-visible SKINs, apparel and
//!   crates that traded on the retail market, priced in PLEX at the retail
//!   ISK/PLEX ratio (infinity_content::retail), plus skill services, a free daily gift and
//!   server-authored expert consumables priced from historical retail observations.
//!   Expert purchases use the ordinary token claim flow to deliver physical items.
//!   Root category IDs have client icons (nes_constants.py); 202 is a server-selected child.
//! * `vaultManager`: the account's PLEX.
//! * `userSvc` redeem tokens (eve/client/script/ui/services/redeemsvc.py): what
//!   purchases and rewards deliver; claiming turns them into items, or free skill
//!   points for the skill-point types the client lists in redeem/data.py.
//! * `seasonalLoginCampaignManager` (loginrewards/client/seasonalLoginCampaignService.py):
//!   the newest seasonal campaign in seasonalCampaignsLoginRewards, one claim per day.
//!
//! Account PLEX is stored exactly up to 36 digits in `game.accounts`; the DAO
//! clamps its client-facing i64 projection. Balance notifications include `userid`.
//! Purchases and redeeming use `game.store_purchases` and `game.redeem_tokens`.
//! Clients cannot display oversized balances exactly.
//! Daily gift, turnover and checkout policies come from the game configuration.

use super::{Call, CallError, CallResult};
use infinity_service::call::db_err;
use crate::client::Client;
use infinity_core::{time::filetime_now, messages};
use infinity_economy::store::{PLX, s};
use marshal::Value;
use tracing::info;
mod notices;
#[cfg(all(test, feature = "tests-economy"))]
#[path = "purchasing/tests.rs"]
mod purchasing_tests;
mod store_manager;
mod vault_manager;
mod user_svc;
mod fast_checkout_service;
mod seasonal_login_campaign_manager;
mod login_reward_facilities;

pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "storeManager" => store_manager::dispatch(c, call).await,
        "vaultManager" => vault_manager::dispatch(c, call).await,
        "userSvc" => user_svc::dispatch(c, call).await,
        "FastCheckoutService" => fast_checkout_service::dispatch(c, call).await,
        "seasonalLoginCampaignManager" => seasonal_login_campaign_manager::dispatch(c, call).await,
        "loginRewardFacilities" => login_reward_facilities::dispatch(c, call).await,
        _ => None,
    }
}

