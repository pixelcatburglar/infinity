//! Shared ordinary and automated mail delivery, mirroring `eve/client/script/ui/services/mail/mailSvc.py`.
//! Uses mail message/status tables and active character, corporation, alliance and list membership.
//! Message, status, reply/forward writes, list charges and ordinary-send facts commit together.
//! Historical mailbox copies survive later organization departures.

use infinity_service::call::{db_err, notify_error, CallError};
use super::{mailing_lists, MAX_BODY, MAX_RECIPIENTS, MAX_TITLE, STATUS_AUTOMATED, STATUS_READ};
use infinity_core::time::filetime_now;
use infinity_core::consts::FILETIME_MINUTE;
use infinity_storage::dao::{characters, mail, alliances, corporations::{registry, settings}};
use infinity_service::corporation as permissions;
use crate::orgs::ROLE_CHAT_MANAGER;
use infinity_storage::{Executor, transaction::TransactionContext};
use infinity_service::outbox::Notifications;
use super::runtime::CommunicationRuntime;
use infinity_core::messages;
use infinity_economy::{market, wallets::{journal, ownership::FinancialOwner}};
use infinity_storage::dao::wallets::journal::Entry;
use infinity_core::consts::wallets::REF_PLAYER_DONATION;
use marshal::Value;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Client appConst.mailStatusMask replied bit.
const STATUS_REPLIED: i32 = 2;
/// Client appConst.mailStatusMask forwarded bit.
const STATUS_FORWARDED: i32 = 4;
/// Client appConst.mailLabel inbox bit.
const LABEL_INBOX: i32 = 1;
/// Client appConst.mailLabel sent bit.
const LABEL_SENT: i32 = 2;
/// Client appConst.mailLabel corporation bit.
const LABEL_CORPORATION: i32 = 4;
/// Client appConst.mailLabel alliance bit.
const LABEL_ALLIANCE: i32 = 8;

pub struct SendMail {
    pub to_chars: Vec<i64>,
    pub to_list: Option<i64>,
    pub to_corp: Option<i64>,
    pub title: String,
    pub body: String,
    pub reply_to: i64,
    pub forwarded_from: i64,
}

pub struct Delivery {
    pub sender: i64,
    pub to_chars: Vec<i64>,
    pub to_list: Option<i64>,
    pub to_corp: Option<i64>,
    pub title: String,
    pub body: String,
    pub sent: i64,
    pub recipients: Vec<i64>,
    pub automated: bool,
}

pub fn validate_content(title: &str, body: &str) -> Result<(), CallError> {
    let configured = usize::try_from(infinity_config::game().mail.title_max_len).unwrap_or(usize::MAX);
    if title.chars().count() > configured.min(MAX_TITLE) || body.chars().count() > MAX_BODY {
        return Err(notify_error(messages::mail::INVALID_CONTENT));
    }
    Ok(())
}

/// Insert one message and its deduplicated status rows in the caller's transaction.
pub async fn deliver(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), input: &Delivery) -> Result<i64, CallError> {
    deliver_to(ex, outbox, input, &input.recipients).await
}

async fn deliver_to(ex: &(impl Executor + ?Sized), outbox: &mut (impl Notifications + ?Sized), input: &Delivery, group: &[i64]) -> Result<i64, CallError> {
    let organization_label = if let Some(owner) = input.to_corp {
        if alliances::exists(ex, owner).await.map_err(db_err)? { LABEL_ALLIANCE } else { LABEL_CORPORATION }
    } else { 0 };
    let to_text = input.to_chars.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let id = mail::insert_message(ex, input.sender, &to_text, input.to_list, input.to_corp, &input.title, &input.body, input.sent).await.map_err(db_err)?;
    let mut recipients: BTreeSet<i64> = group.iter().copied().collect();
    recipients.extend(input.to_chars.iter().copied());
    if !input.automated {
        recipients.insert(input.sender);
    }
    // mailSvc.py:OnMailSent derives labels from the explicit header and category, not expansion.
    let rows: Vec<_> = recipients.iter().map(|&ch| {
        let explicit = input.to_chars.contains(&ch);
        let mut labels = if explicit { LABEL_INBOX } else { 0 };
        labels |= organization_label;
        if !input.automated && ch == input.sender { labels |= LABEL_SENT; }
        let status = if input.automated { STATUS_AUTOMATED } else if ch == input.sender && !explicit && input.to_list.is_none() && input.to_corp.is_none() { STATUS_READ } else { 0 };
        (ch, status, labels)
    }).collect();
    mail::insert_statuses(ex, id, &rows).await.map_err(db_err)?;
    let explicit = Value::list(input.to_chars.iter().copied().map(Value::Int));
    for ch in recipients {
        if !input.automated && ch == input.sender { continue; }
        outbox.notify_pilot(ch, "OnMailSent", vec![
            Value::Int(id), Value::Int(input.sender), Value::Int(input.sent), explicit.clone(),
            input.to_list.map(Value::Int).unwrap_or(Value::None),
            input.to_corp.map(Value::Int).unwrap_or(Value::None),
            Value::unicode(input.title.as_str()),
            Value::Int(if input.automated { STATUS_AUTOMATED as i64 } else { 0 }),
        ]);
    }
    Ok(id)
}

pub async fn send_mail<R: CommunicationRuntime>(db: &impl TransactionContext<R::Outbox>, runtime: &R, me: i64, _corpid: Option<i64>, mut input: SendMail) -> Result<i64, CallError> {
    if me <= 0 { return Err(notify_error(messages::mail::SELECT_CHARACTER)); }
    if input.to_chars.len() > MAX_RECIPIENTS { return Err(notify_error(messages::TOO_MANY_MAIL_RECIPIENTS)); }
    if input.to_chars.iter().any(|id| *id <= 0) || input.to_list.is_some_and(|id| id <= 0) || input.to_corp.is_some_and(|id| id <= 0) || input.reply_to < 0 || input.forwarded_from < 0 || (input.to_list.is_some() && input.to_corp.is_some()) {
        return Err(notify_error(messages::mail::INVALID_ARGUMENT));
    }
    if input.to_chars.is_empty() && input.to_list.is_none() && input.to_corp.is_none() {
        return Err(notify_error(messages::MAIL_RECIPIENT_REQUIRED));
    }
    validate_content(&input.title, &input.body)?;
    input.to_chars.sort_unstable();
    input.to_chars.dedup();
    let occurred_at = filetime_now();
    let sent = occurred_at / FILETIME_MINUTE * FILETIME_MINUTE;
    let mut originals = [(input.reply_to, STATUS_REPLIED), (input.forwarded_from, STATUS_FORWARDED)];
    originals.sort_by_key(|(id, _)| *id);
    let delivery = Arc::new(Delivery {
        sender: me, to_chars: input.to_chars, to_list: input.to_list, to_corp: input.to_corp,
        title: input.title, body: input.body, sent, recipients: Vec::new(), automated: false,
    });
    let organization_corp = if delivery.to_corp.is_some() {
        Some(permissions::load(db, me).await?.filter(|a| a.live).ok_or_else(|| notify_error(messages::mail::SELECT_CHARACTER))?.corporation)
    } else { None };
    // A list send may mutate two personal wallets; retain the shared economy lock
    // through commit and dispatch. Personal/organization mail does not acquire it.
    let _economy = if delivery.to_list.is_some() { Some(market::lock().await) } else { None };
    db.transaction(
        |tx, outbox: &mut R::Outbox| {
            let input = Arc::clone(&delivery);
            Box::pin(async move {
                if input.to_list.is_none() && input.to_corp.is_none() && characters::lookup::find(tx, "", Some(me)).await.map_err(db_err)?.is_none() {
                    return Err(notify_error(messages::mail::SELECT_CHARACTER));
                }
                for &ch in &input.to_chars {
                    if characters::lookup::find(tx, "", Some(ch)).await.map_err(db_err)?.is_none() {
                        return Err(notify_error(messages::mail::INVALID_MEMBER));
                    }
                }
                let recipients = if let Some(list_id) = input.to_list {
                    let list = infinity_storage::dao::mailing_lists::get_for_update(tx, list_id).await.map_err(db_err)?
                        .ok_or_else(|| notify_error(messages::mail::LIST_NOT_FOUND))?;
                    let cost = mailing_lists::authorize_sender(tx, &list, me).await?;
                    if !cost.is_zero() {
                        // The charge is a bilateral personal-wallet transfer, not
                        // a communications-authority service tax.
                        let entry = Entry {
                            actor_id: me, entry_type_id: REF_PLAYER_DONATION, owner_id1: me,
                            owner_id2: list.owner_id, reference_id: list_id,
                            created_at: occurred_at, description: messages::mail::LIST_MAIL_CHARGE,
                            market_transaction_id: None, order_id: None, side: 0,
                        };
                        journal::transfer(tx, outbox, FinancialOwner::cash(me), FinancialOwner::cash(list.owner_id), cost, &entry).await?;
                    }
                    infinity_storage::dao::mailing_lists::recipient_ids(tx, list_id).await.map_err(db_err)?
                } else if let Some(owner) = input.to_corp {
                    let corp = organization_corp.ok_or_else(|| notify_error(messages::mail::SELECT_CHARACTER))?;
                    if !registry::lock_admission(tx, &[owner], &[corp], &[me]).await.map_err(db_err)? {
                        return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
                    }
                    let authority = permissions::load(tx, me).await?.filter(|a| a.live && a.corporation == corp)
                        .ok_or_else(|| notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))?;
                    if owner == corp {
                        let restricted = settings::mail_restriction(tx, corp).await.map_err(db_err)?
                            .ok_or_else(|| notify_error(messages::MAIL_ONLY_TO_OWN_CORPORATION))?;
                        if restricted && !permissions::allows(&authority, corp, ROLE_CHAT_MANAGER) {
                            return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
                        }
                        characters::members::active_ids(tx, corp).await.map_err(db_err)?
                    } else {
                        let membership = alliances::corporation_membership(tx, corp).await.map_err(db_err)?
                            .filter(|m| m.alliance == owner)
                            .ok_or_else(|| notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))?;
                        if !alliances::exists(tx, membership.alliance).await.map_err(db_err)?
                            || !permissions::allows(&authority, corp, ROLE_CHAT_MANAGER) {
                            return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION));
                        }
                        alliances::pilots(tx, Some(owner), None).await.map_err(db_err)?
                    }
                } else { Vec::new() };
                let id = deliver_to(tx, outbox, &input, &recipients).await?;
                for (original, bit) in originals {
                    if original > 0 { mail::mark_original(tx, original, me, bit).await.map_err(db_err)?; }
                }
                super::runtime::MailEvents::mail_sent(outbox, me, id, occurred_at);
                Ok(id)
            })
        },
        |id, outbox| std::future::ready(runtime.dispatch(id, outbox)),
    ).await
}

#[cfg(test)]
mod tests;
