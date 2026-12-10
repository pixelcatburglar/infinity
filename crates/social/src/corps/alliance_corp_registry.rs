//! Closed alliance founding and corporation-side alliance applications.
//! Uses the shared exact wallet owner and alliance ledger in the caller's transaction.
//! Sovereignty admission and live law marking are provided at the original write boundary.
use crate::alliances::{self, admission, runtime::AllianceEffects, *};
use infinity_storage::{Executor, dao::alliances as dao};
use infinity_service::{call::{db_err, notify_error, CallError, CallResult}, outbox::Notifications};
use infinity_core::messages;
use marshal::Value;
use infinity_service::corporation::{self as permissions, membership, is_player_corp};
use infinity_service::identity::Identity;
use infinity_core::consts::{ORG_NAME_MAX_LENGTH, ORG_NAME_MIN_LENGTH, ORG_SHORT_NAME_MAX_LENGTH, ORG_SHORT_NAME_MIN_LENGTH};
use infinity_core::time::filetime_now;
use infinity_storage::dao::corporations::registry;
use infinity_economy::wallets::WalletEvents;
/// Client appConst.refAllianceRegistrationFee.
const REF_REGISTRATION: i32 = 48;
/// The CEO of a player corporation that isn't in an alliance yet.
pub async fn unallied_ceo_corp(db: &(impl Executor + ?Sized), me: i64) -> Result<i64, CallError> {
    let (corp, _) = membership(db, me).await?;
    if !is_player_corp(corp) || !permissions::is_active_ceo(db, me, corp).await? {
        return Err(notify_error(messages::PLAYER_CORP_CEO_REQUIRED));
    }
    let allied = dao::corporation_alliance(db, corp).await.map_err(db_err)?;
    if allied.is_some() {
        return Err(notify_error(messages::CORP_ALREADY_IN_ALLIANCE));
    }
    Ok(corp)
}

pub async fn validate_name(db: &(impl Executor + ?Sized), name: &str, short_name: &str) -> Result<(), CallError> {
    if !(ORG_NAME_MIN_LENGTH..=ORG_NAME_MAX_LENGTH).contains(&name.chars().count()) {
        return Err(notify_error(messages::ALLIANCE_NAME_LENGTH_INVALID));
    }
    if !(ORG_SHORT_NAME_MIN_LENGTH..=ORG_SHORT_NAME_MAX_LENGTH).contains(&short_name.chars().count()) || !short_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return Err(notify_error(messages::ALLIANCE_SHORT_NAME_INVALID));
    }
    let taken = dao::name_taken(db, &name, &short_name).await.map_err(db_err)?;
    if taken {
        return Err(notify_error(messages::ALLIANCE_NAME_OR_SHORT_NAME_TAKEN));
    }
    Ok(())
}

pub async fn found<O: AllianceEffects + WalletEvents>(ex: &(impl Executor + ?Sized), outbox: &mut O, identity: &Identity, corp: i64, applications: &[i64], name: &str, short_name: &str, description: &str, url: &str, gm: bool, rules: &alliances::policy::Policy, admitted: &O::Admitted, mark_written: impl FnOnce() + Send) -> Result<i64, CallError> {
    let me = identity.char_id;
    let creation_fee = rules.creation_fee;
                if !registry::lock_admission(ex, applications, &[corp], &[me]).await.map_err(db_err)? { return Err(notify_error(messages::PLAYER_CORP_CEO_REQUIRED)); }
                admission::ceo(ex, &identity, corp).await?;
                if dao::live_corporation_alliance(ex, corp).await.map_err(db_err)? != Some(None) { return Err(notify_error(messages::CORP_ALREADY_IN_ALLIANCE)); }
                if dao::name_taken(ex, &name, &short_name).await.map_err(db_err)? { return Err(notify_error(messages::ALLIANCE_NAME_OR_SHORT_NAME_TAKEN)); }
                dao::lock_applications(ex, corp).await.map_err(db_err)?;
                if dao::applications(ex, dao::ApplicationFilter::Corporation(corp)).await.map_err(db_err)?.iter().any(|a| applications.binary_search(&a.alliance).is_err()) {
                    return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
                }
                mark_written();
                if !gm {
                    infinity_economy::wallets::journal::debit(ex, outbox, infinity_economy::wallets::ownership::FinancialOwner::cash(corp), creation_fee, &infinity_storage::dao::wallets::journal::Entry {
                        actor_id: me, entry_type_id: REF_REGISTRATION, owner_id1: corp, owner_id2: rules.maintenance_creditor,
                        reference_id: corp, created_at: filetime_now(), description: "Alliance registration",
                        market_transaction_id: None, order_id: None, side: 0,
                    }).await?;
                }
                let created = filetime_now();
                let id = dao::create(ex, &name, &short_name, &description, &url, corp, me, created).await.map_err(db_err)?;
                set_alliance(ex, outbox, corp, Some(id), created, admitted).await?;
                alliances::queue_founded(ex, outbox, id, corp).await?;
                alliances::billing::issue(ex, outbox, id, created, rules, created).await?;
                for app in dao::delete_other_applications(ex, corp, id, APP_NEW).await.map_err(db_err)? {
                    queue_application_changed(ex, outbox, app.alliance, corp, Some(application_line(app))).await?;
                }
                Ok(id)
}

pub async fn application_write(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, identity: &Identity, corp: i64, alliance: i64, text: Option<String>, now: i64) -> CallResult {
            if !registry::lock_admission(ex, &[alliance], &[corp], &[identity.char_id]).await.map_err(db_err)? {
                return Err(notify_error(messages::PLAYER_CORP_CEO_REQUIRED));
            }
            dao::lock_applications(ex, corp).await.map_err(db_err)?;
            admission::ceo(ex, &identity, corp).await?;
            let old = application_line_of(ex, alliance, corp).await?;
            if let Some(text) = text {
                if dao::live_corporation_alliance(ex, corp).await.map_err(db_err)? != Some(None) {
                    return Err(notify_error(messages::CORP_ALREADY_IN_ALLIANCE));
                }
                if !dao::exists(ex, alliance).await.map_err(db_err)? { return Err(notify_error(messages::ALLIANCE_NOT_FOUND)); }
                if dao::store_application(ex, alliance, corp, &text, APP_NEW, now).await.map_err(db_err)? != 1 {
                    return Err(CallError::User { msg: messages::MSG_CANT_APPLY_TWICE_TO_ALLIANCE.into(), dict: vec![] });
                }
            } else if let Some(row) = &old {
                let state = row[4].as_int().unwrap_or(0) as i32;
                if state != APP_NEW && state != APP_REJECTED { return Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID)); }
                if dao::delete_application(ex, alliance, corp, state).await.map_err(db_err)? != 1 {
                    return Err(notify_error(messages::ALLIANCE_APPLICATION_NOT_FOUND));
                }
            } else { return Ok(Value::None); }
            queue_application_changed(ex, outbox, alliance, corp, old).await?;
            Ok(Value::None)
}

pub async fn applications(ex: &(impl Executor + ?Sized), identity: &Identity, corp: i64) -> CallResult {
                    if !registry::lock_admission(ex, &[], &[corp], &[identity.char_id]).await.map_err(db_err)?
                        || admission::actor_corp(ex, &identity).await? != corp {
                        return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
                    }
                    let rows = dao::applications(ex, dao::ApplicationFilter::Corporation(corp)).await.map_err(db_err)?;
                    let header = application_header();
                    let rows = rows.into_iter().map(|r| (r.alliance, header.row(&application_line(r)))).collect();
                    Ok(indexed_rowset(&header, "allianceID", rows))
}
