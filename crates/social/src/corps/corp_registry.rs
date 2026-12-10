//! Corporation application, admission and founding business for corpRegistry.
//! Uses current corporation authority, admission-locked game rows and canonical financial
//! ownership. The server retains law acknowledgement and World publication adapters.
use super::*;
use infinity_storage::dao::corporations::dispatch as dispatch_dao;
use std::sync::Arc;
pub mod welcome_mail;
pub mod dispatch;
pub mod inputs;
pub mod org_social;
pub mod mail_settings;

/// Open server application states used by the corporation UI.
pub(super) const OPEN_APPLICATION: [i32; 3] = [APP_APPLIED, APP_ACCEPTED_BY_CORPORATION, APP_INVITED_BY_CORPORATION];
/// Maximum returned historical corporation applications.
const OLD_APPLICATION_LIMIT: i64 = 100;
pub struct FoundInput {
    pub name: String,
    pub ticker: String,
    pub description: String,
    pub url: String,
    pub tax: f64,
    pub lp_tax: f64,
    pub recruiting: bool,
    pub friendly: bool,
    pub shapes: [Option<i32>; 7],
}

/// The one insert that allocates a corporation ID maps sequence exhaustion to the
/// player refusal; every other creation failure stays an internal error.
pub(super) fn create_error(error: infinity_storage::Error) -> CallError {
    if matches!(&error, infinity_storage::Error::Postgres(e) if e.code() == Some(&tokio_postgres::error::SqlState::SEQUENCE_GENERATOR_LIMIT_EXCEEDED)) { notify_error(messages::corporations::CORPORATION_IDS_EXHAUSTED) } else { db_err(error) }
}
async fn insert_application<C, O, D>(db: &C, me: i64, target: i64, text: String, dispatch: D) -> CallResult
where C: TransactionContext<O>, O: Default + Notifications, D: FnOnce(Value, O) -> CallResult + Send {
    if !is_player_corp(target) {
        return Err(notify_error(messages::NPC_CORP_DOES_NOT_ACCEPT_APPLICATIONS));
    }
    let old = membership(db, me).await?.0;
    let now = filetime_now();
    db.transaction(
        |tx, outbox: &mut O| {
            let text = text.clone();
            Box::pin(async move {
                if !registry::lock_admission(tx, &[], &[old, target], &[me]).await.map_err(db_err)? {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                if membership(tx, me).await?.0 != old || !registry::active_character(tx, me).await.map_err(db_err)? {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                if old == target {
                    return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
                }
                match dispatch_dao::recruiting(tx, target).await.map_err(db_err)? {
                    None => return Err(notify_error(messages::CORP_NOT_FOUND)),
                    Some(false) => return Err(notify_error(messages::CORP_NOT_RECRUITING)),
                    Some(true) => {}
                }
                let id = dispatch_dao::insert_application(tx, target, me, &text, APP_APPLIED, now, &OPEN_APPLICATION).await.map_err(db_err)?
                    .ok_or_else(|| notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED))?;
                audit::event(tx, me, me, target, audit::APPLIED, now).await?;
                queue_application_id(tx, outbox, id).await?;
                Ok(Value::None)
            })
        },
        |value, outbox| std::future::ready(dispatch(value, outbox)),
    ).await
}

async fn insert_invitation<C, O, D>(db: &C, me: i64, target: i64, dispatch: D) -> CallResult
where C: TransactionContext<O>, O: Default + Notifications, D: FnOnce(Value, O) -> CallResult + Send {
    let old = membership(db, me).await?.0;
    let target_corp = registry::character_corp(db, target).await.map_err(db_err)?;
    let now = filetime_now();
    db.transaction(
        |tx, outbox: &mut O| Box::pin(async move {
            if !registry::lock_admission(tx, &[], &[old, target_corp.unwrap_or(0)], &[me, target]).await.map_err(db_err)? {
                return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
            }
            let (corp, roles) = membership(tx, me).await?;
            if corp != old || !is_player_corp(corp) || roles & (ROLE_PERSONNEL_MANAGER | ROLE_DIRECTOR) == 0 || !registry::active_character(tx, me).await.map_err(db_err)? {
                return Err(notify_error(messages::PERSONNEL_MANAGER_REQUIRED_TO_INVITE));
            }
            if registry::character_corp(tx, target).await.map_err(db_err)? != target_corp {
                return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
            }
            if dispatch_dao::recruiting(tx, corp).await.map_err(db_err)?.is_none() {
                return Err(notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED));
            }
            let id = dispatch_dao::insert_invitation(tx, corp, target, APP_INVITED_BY_CORPORATION, now, &OPEN_APPLICATION).await.map_err(db_err)?
                .ok_or_else(|| notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED))?;
            queue_application_id(tx, outbox, id).await?;
            Ok(Value::None)
        }),
        |value, outbox| std::future::ready(dispatch(value, outbox)),
    ).await
}

fn application_row(r: &registry::Application) -> Value {
    keyval([
        ("applicationID", Value::Int(r.application_id)),
        ("corporationID", Value::Int(r.corporation_id)),
        ("characterID", Value::Int(r.character_id)),
        ("applicationText", Value::unicode(r.application_text.clone())),
        ("status", Value::Int(r.status as i64)),
        ("applicationDateTime", Value::Int(r.created)),
        ("customMessage", Value::unicode(r.custom_message.clone())),
    ])
}

pub(super) async fn queue_application(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, r: &registry::Application) -> Result<(), CallError> {
    let args = vec![Value::Int(r.corporation_id), Value::Int(r.character_id), Value::Int(r.application_id), application_row(r)];
    outbox.notify_pilot(r.character_id, "OnCorporationApplicationChanged", args.clone());
    for manager in registry::application_managers(db, r.corporation_id, ROLE_PERSONNEL_MANAGER | ROLE_DIRECTOR).await.map_err(db_err)? {
        if manager != r.character_id {
            outbox.notify_pilot(manager, "OnCorporationApplicationChanged", args.clone());
        }
    }
    Ok(())
}

pub(super) async fn queue_application_id(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, id: i64) -> Result<(), CallError> {
    let r = registry::application(db, id).await.map_err(db_err)?
        .ok_or_else(|| notify_error(messages::CORP_APPLICATION_ALREADY_PROCESSED))?;
    queue_application(db, outbox, &r).await?;
    notifications::application(db, outbox, &r).await
}

async fn corporation_applications(db: &(impl Executor + ?Sized), me: i64, bound: i64, old: bool) -> CallResult {
    let (corp, roles) = membership(db, me).await?;
    if corp != bound || roles & (ROLE_PERSONNEL_MANAGER | ROLE_DIRECTOR) == 0 || !registry::active_character(db, me).await.map_err(db_err)? {
        return Err(notify_error(messages::PERSONNEL_MANAGER_REQUIRED_FOR_APPLICATION));
    }
    if old {
        let rows = registry::old_corporation_applications(db, corp, &OPEN_APPLICATION).await.map_err(db_err)?;
        Ok(Value::list(rows.iter().map(application_row)))
    } else {
        applications(db, registry::ApplicationFilter::Corporation, corp, false).await
    }
}

/// Open applications grouped by `key` (corporation or character): {id: [application]}.
async fn applications(db: &(impl Executor + ?Sized), filter: registry::ApplicationFilter, arg: i64, by_corp: bool) -> CallResult {
    let rows = registry::applications(db, filter, arg, &OPEN_APPLICATION).await.map_err(db_err)?;
    let mut grouped: Vec<(i64, Vec<Value>)> = vec![];
    for r in &rows {
        let key = if by_corp { r.corporation_id } else { r.character_id };
        match grouped.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(application_row(r)),
            None => grouped.push((key, vec![application_row(r)])),
        }
    }
    Ok(Value::Dict(grouped.into_iter().map(|(k, v)| (Value::Int(k), Value::List(v))).collect()))
}

async fn old_applications(db: &(impl Executor + ?Sized), me: i64) -> CallResult {
    let rows = registry::old_applications(db, me, &OPEN_APPLICATION, OLD_APPLICATION_LIMIT).await.map_err(db_err)?;
    Ok(Value::list(rows.iter().map(application_row)))
}

async fn update_abilities<C: TransactionContext<()>>(db: &C, sde: &Arc<Sde>, corp: i64, me: i64) -> CallResult {
    let sde = sde.clone();
    let now = filetime_now();
    db.transaction(
        |tx, _: &mut ()| {
            let sde = sde.clone();
            Box::pin(async move {
                if !registry::lock_admission(tx, &[], &[corp], &[me]).await.map_err(db_err)?
                    || !permissions::is_active_ceo(tx, me, corp).await? {
                    return Err(notify_error(messages::PLAYER_CORP_CEO_REQUIRED));
                }
                let limit = abilities::capacity(tx, &sde, me, now).await?;
                if registry::set_member_limit(tx, corp, me, limit).await.map_err(db_err)? != 1 {
                    return Err(notify_error(messages::PLAYER_CORP_CEO_REQUIRED));
                }
                Ok(Value::Bool(true))
            })
        },
        |value, ()| std::future::ready(Ok(value)),
    ).await
}
/// A member row (bco_members, corp_ui_member_*).
fn member_row(r: &registry::Member, corp: i64) -> Value {
    let (roles, grantable) = (r.roles, r.grantable_roles);
    keyval([
        ("characterID", Value::Int(r.character_id)),
        ("corporationID", Value::Int(corp)),
        ("roles", Value::Int(roles)),
        ("grantableRoles", Value::Int(grantable)),
        ("rolesAtHQ", Value::Int(r.roles_hq)),
        ("grantableRolesAtHQ", Value::Int(r.grantable_hq)),
        ("rolesAtBase", Value::Int(r.roles_base)),
        ("grantableRolesAtBase", Value::Int(r.grantable_base)),
        ("rolesAtOther", Value::Int(r.roles_other)),
        ("grantableRolesAtOther", Value::Int(r.grantable_other)),
        ("baseID", r.base.map(Value::Int).unwrap_or(Value::None)),
        ("titleMask", Value::Int(r.title_mask)),
        ("title", Value::unicode(r.title.clone())),
        ("startDateTime", Value::Int(r.start_date)),
        ("divisionID", Value::Int(r.division)),
        ("squadronID", Value::Int(r.squadron)),
        ("blockRoles", Value::Bool(r.blocked)),
        ("accountKey", Value::Int(ACCOUNT_CASH as i64)),
    ])
}
