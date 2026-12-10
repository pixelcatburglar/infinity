//! Corporation application decision admission and membership transaction body.
//! Uses current-membership and immutable application facts, capacity snapshots and the
//! canonical mail producer in the same transaction. Law publication remains upper.
use super::*;
use super::corp_registry::{queue_application, queue_application_id, OPEN_APPLICATION};
use infinity_storage::dao::corporations::dispatch as dispatch_dao;

#[derive(Clone)]
pub struct Decision {
    pub app_id: i64,
    pub character: i64,
    pub corporation: i64,
    pub status: i32,
    pub text: String,
    pub message: String,
    pub date: Option<i64>,
    pub applicant: i64,
    pub target_corp: i64,
    pub old: i64,
    pub actor_corp: i64,
    pub bound: i64,
    pub now: i64,
}

impl Decision {
    pub fn joins_corporation(&self) -> bool { self.status == APP_ACCEPTED_BY_CHARACTER }
}

pub async fn prepare(db: &(impl Executor + ?Sized), me: i64, call: &Call<'_>) -> Result<Decision, CallError> {
    if call.args.len() != 7 {
        return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
    }
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int());
    let (Some(app_id), Some(character), Some(corporation), Some(status)) = (int(0), int(1), int(2), int(4).map(|v| v as i32)) else {
        return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
    };
    let text = call.args.get(3).and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default();
    let message = call.args.get(5).and_then(|v| v.as_text()).map(|t| t.into_owned()).unwrap_or_default();
    let date = call.args.get(6).and_then(|v| v.as_int());
    let Some(r) = registry::application(db, app_id).await.map_err(db_err)? else {
        return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
    };
    let applicant = r.character_id;
    let target_corp = r.corporation_id;
    let old = membership(db, applicant).await?.0;
    let actor_corp = membership(db, me).await?.0;
    let bound = match call.bind_params {
        Some(p) => p.as_int().or_else(|| p.items().and_then(|t| t.first()?.as_int())).unwrap_or(0),
        None => actor_corp,
    };
    let now = filetime_now();
    Ok(Decision { app_id, character, corporation, status, text, message, date, applicant, target_corp, old, actor_corp, bound, now })
}

pub async fn decide_in(tx: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl runtime::GovernanceEffects, me: i64, decision: Decision, online: impl FnOnce() -> bool + Send, mark_written: impl FnOnce() + Send) -> Result<bool, CallError> {
    let Decision { app_id, character, corporation, status, text, message, date, applicant, target_corp, old, actor_corp, bound, now } = decision;
                if !registry::lock_admission(tx, &[], &[old, actor_corp, target_corp], &[me, applicant]).await.map_err(db_err)? {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(db_err)?;
                let Some(r) = registry::application(tx, app_id).await.map_err(db_err)? else {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                };
                if r.corporation_id != corporation || r.character_id != character || r.application_text != text || date.is_some_and(|d| d != r.created)
                    || membership(tx, applicant).await?.0 != old || membership(tx, me).await?.0 != actor_corp || bound != actor_corp
                    || !registry::active_character(tx, applicant).await.map_err(db_err)?
                    || !registry::active_character(tx, me).await.map_err(db_err)?
                    || dispatch_dao::recruiting(tx, corporation).await.map_err(db_err)?.is_none() {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                let current = r.status;
                let valid = match (current, status) {
                    (APP_APPLIED, APP_ACCEPTED_BY_CORPORATION | APP_REJECTED_BY_CORPORATION) => true,
                    (APP_ACCEPTED_BY_CORPORATION | APP_INVITED_BY_CORPORATION, APP_ACCEPTED_BY_CHARACTER | APP_REJECTED_BY_CHARACTER | APP_WITHDRAWN_BY_CHARACTER) => true,
                    (APP_APPLIED, APP_WITHDRAWN_BY_CHARACTER) => true,
                    _ => false,
                };
                if !valid { return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED)); }
                let by_character = matches!(status, APP_ACCEPTED_BY_CHARACTER | APP_REJECTED_BY_CHARACTER | APP_WITHDRAWN_BY_CHARACTER);
                if by_character && character != me {
                    return Err(notify_error(messages::CORP_APPLICATION_NOT_OWNED));
                }
                if !by_character {
                    let (my_corp, roles) = membership(tx, me).await?;
                    if my_corp != corporation || roles & (ROLE_PERSONNEL_MANAGER | ROLE_DIRECTOR) == 0 {
                        return Err(notify_error(messages::PERSONNEL_MANAGER_REQUIRED_FOR_APPLICATION));
                    }
                }
                if status == APP_ACCEPTED_BY_CHARACTER && old == corporation {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                if status == APP_ACCEPTED_BY_CHARACTER && is_player_corp(corporation) {
                    let Some((ceo, saved, count)) = registry::capacity(tx, corporation).await.map_err(db_err)? else {
                        return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                    };
                    let limit = match saved {
                        Some(limit) => limit,
                        None => {
                            let ceo = ceo.ok_or_else(|| CallError::Internal(anyhow::anyhow!("legacy corporation has no CEO for capacity snapshot")))?;
                            let limit = abilities::capacity(tx, &sde, ceo, now).await?;
                            if registry::set_member_limit(tx, corporation, ceo, limit).await.map_err(db_err)? != 1 {
                                return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                            }
                            limit
                        }
                    };
                    if count >= limit { return Ok(true); }
                }
                if status == APP_ACCEPTED_BY_CHARACTER {
                    let (old, _) = membership(tx, character).await?;
                    if is_player_corp(old) {
                        let admission = exit::admit(tx, online, character, character, old, true, now).await?;
                        if !matches!(admission, exit::Admission::Ready) {
                            return Err(exit::refusal(admission));
                        }
                    }
                }
                let message = if message.is_empty() { &r.custom_message } else { &message };
                mark_written();
                let affected = registry::update_application(tx, app_id, status, message, current).await.map_err(db_err)?;
                if affected == 0 {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                if status == APP_ACCEPTED_BY_CHARACTER {
                    let (old, _) = membership(tx, character).await?;
                    if is_player_corp(old) && ceo_of(tx, old).await? == Some(character) {
                        return Err(notify_error(messages::CEO_MUST_LEAVE_CORP_BEFORE_JOINING));
                    }
                    if !set_corp(tx, &sde, outbox, character, me, corporation, [0; 4], now).await? {
                        return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                    }
                    outbox.corporation_joined(app_id, character, corporation, now);
                    if let Some(body) = dispatch_dao::welcome_mail(tx, corporation).await.map_err(db_err)?.filter(|body| !body.is_empty()) {
                        let input = crate::mail::delivery::Delivery {
                            sender: corporation, to_chars: vec![character], to_list: None, to_corp: None,
                            title: messages::corps::WELCOME_MAIL_TITLE.to_owned(), body, sent: now,
                            recipients: Vec::new(), automated: true,
                        };
                        crate::mail::delivery::deliver(tx, outbox, &input).await?;
                    }
                    let withdrawn = registry::withdraw_applications(tx, character, app_id, APP_WITHDRAWN_BY_CHARACTER, &OPEN_APPLICATION).await.map_err(db_err)?;
                    for application in &withdrawn {
                        queue_application(tx, outbox, application).await?;
                        notifications::application(tx, outbox, application).await?;
                    }
                }
                queue_application_id(tx, outbox, app_id).await?;
                Ok(false)
}
