//! Corporation founding transaction body for corpRegistry and GM callers.
//! Admission, skill/capacity checks, the canonical wallet debit and membership writes share
//! the caller's transaction. Live law observation and written marking are supplied at their
//! original positions; law publication stays in the server.
use super::*;
use super::corp_registry::{FoundInput, create_error};
/// Client appConst.corporationStartupCost.
const STARTUP_COST: i128 = 1_599_800;
use infinity_economy::wallets::WalletEvents;
/// Client appConst.refCorporationRegistrationFee.
const REF_REGISTRATION: i32 = 39;

pub async fn found_in<O: runtime::GovernanceEffects + WalletEvents>(tx: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut O, me: i64, current: i64, station: i64, input: FoundInput, gm: bool, online: impl FnOnce() -> bool + Send, mark_written: impl FnOnce() + Send) -> Result<i64, CallError> {
    let FoundInput { name, ticker, description, url, tax, lp_tax, recruiting, friendly, shapes } = input;
    if !registry::lock_admission(tx, &[], &[current], &[me]).await.map_err(db_err)?
        || !registry::active_character(tx, me).await.map_err(db_err)?
        || membership(tx, me).await?.0 != current {
        return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
    }
    infinity_storage::dao::characters::selection::lock_character(tx, me).await.map_err(db_err)?;
    if is_player_corp(current) && ceo_of(tx, current).await? == Some(me) {
        return Err(notify_error(messages::ALREADY_CORP_CEO_MUST_RESIGN_OR_CLOSE));
    }
    if is_player_corp(current) {
        let admission = exit::admit(tx, online, me, me, current, true, filetime_now()).await?;
        if !matches!(admission, exit::Admission::Ready) {
            return Err(exit::refusal(admission));
        }
    }
    let now = filetime_now();
    if !gm {
        let skill = infinity_service::skills::snapshot_at(tx, sde, me, now).await?.level(SKILL_CORPORATION_MANAGEMENT);
        if i64::from(skill) < infinity_config::game().corporations.min_management_skill_level {
            return Err(notify_error(messages::CORPORATION_MANAGEMENT_SKILL_REQUIRED));
        }
    }
    let result = registry::name_taken(tx, &name, &ticker).await.map_err(db_err)?;
    if result.taken || sde.npc_corporations.iter().any(|corp| {
        corp.lower_name.as_deref() == Some(result.lower_name.as_str())
            || corp.upper_ticker.as_deref() == Some(ticker.as_str())
    }) {
        return Err(notify_error(messages::CORP_NAME_OR_SHORT_NAME_TAKEN));
    }
    let member_limit = abilities::capacity(tx, sde, me, now).await?;
    mark_written();
    if !gm {
        infinity_economy::wallets::journal::debit(tx, outbox, infinity_economy::wallets::ownership::FinancialOwner::cash(me), infinity_core::isk::IskAmount::from_whole_isk(STARTUP_COST).ok_or(infinity_core::isk::AmountError)?, &infinity_storage::dao::wallets::journal::Entry {
            actor_id: me, entry_type_id: REF_REGISTRATION, owner_id1: me, owner_id2: infinity_core::consts::OWNER_SCC,
            reference_id: station, created_at: now, description: "Corporation registration",
            market_transaction_id: None, order_id: None, side: 0,
        }).await?;
    }
    let id = registry::create(tx, &registry::NewCorporation {
        name: &name, ticker: &ticker, description: &description, url: &url,
        tax, lp_tax, ceo: me, station, recruiting, friendly, shapes, now, member_limit: Some(member_limit),
    }).await.map_err(create_error)?;
    if !infinity_storage::dao::corporations::shares::initialize(tx, id, infinity_config::game().corporations.initial_shares).await.map_err(db_err)? {
        return Err(CallError::Internal(anyhow::anyhow!("new corporation share issuance could not be initialized")));
    }
    set_corp(tx, sde, outbox, me, me, id, sde.corporation_roles.scope_masks(), now).await?;
    audit::event(tx, me, me, id, audit::CREATED, now).await?;
    audit::event(tx, me, me, id, audit::BECAME_CEO, now).await?;
    outbox.corporation_joined(id, me, id, now);
    Ok(id)
}
