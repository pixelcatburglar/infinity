//! Corporation registry, membership, governance and ledger business for the corporation UI.
//! Reads the shared corporation authority and game corporation tables; live law, sovereignty,
//! custody and scheduler effects are supplied by the server adapters.
use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult};
use infinity_service::values::keyval;
use infinity_service::corporation::{self as permissions, is_player_corp, membership};
use infinity_service::outbox::Notifications;
use infinity_storage::{Executor, transaction::TransactionContext};
use infinity_storage::dao::corporations::registry;
use infinity_core::consts::{ACCOUNT_CASH, CORPORATION_TYPE_PLAYER, CORP_DIVISION_NAME_COUNT, FILETIME_SECOND, FILETIME_UNIX_EPOCH, ROLE_DIRECTOR};
use infinity_core::{messages, time::filetime_now};
use infinity_sde::Sde;
use marshal::{DbRowDescriptor, DbType, Value};

/// SDE invTypes: Corporation Management skill.
const SKILL_CORPORATION_MANAGEMENT: i32 = 3363;
/// Client appConst.corpRolePersonnelManager.
const ROLE_PERSONNEL_MANAGER: i64 = 128;
/// Client corporation application status values.
const APP_APPLIED: i32 = 0;
const APP_ACCEPTED_BY_CHARACTER: i32 = 2;
const APP_REJECTED_BY_CHARACTER: i32 = 3;
const APP_REJECTED_BY_CORPORATION: i32 = 4;
const APP_ACCEPTED_BY_CORPORATION: i32 = 6;
const APP_WITHDRAWN_BY_CHARACTER: i32 = 7;
const APP_INVITED_BY_CORPORATION: i32 = 8;
mod abilities;
pub mod audit;
pub mod notifications;
pub mod shares;
pub mod dividends;
pub mod members;
pub mod ceo;
pub mod runtime;
pub mod exit;
pub mod pending_kicks;
pub mod roles;
/// Client appConst.CTV_ADD, CTV_REMOVE and CTV_SET.
const CTV_ADD: i64 = 1;
const CTV_REMOVE: i64 = 2;
const CTV_SET: i64 = 3;
/// Client corporation title mask: sixteen title bits.
const TITLE_COUNT: usize = 16;
pub mod initialization;
pub mod alliance_corp_registry;
pub mod votes;
pub mod vote_request;
pub mod vote_close;
pub mod sanctions;
pub mod item_locks;
pub mod item_locking;
pub mod corp_registry;
pub mod founding;
pub mod applications;
pub mod profile;
pub mod leadership;
pub mod medals;
pub mod recruitment;
pub mod corp_rec_proxy;
pub mod aggression;
pub mod corp_station_mgr;
pub async fn ceo_of(db: &(impl Executor + ?Sized), corp: i64) -> Result<Option<i64>, CallError> {
    registry::ceo_of(db, corp).await.map_err(db_err)
}

/// Move a character into `corp` with `roles`, recording the employment and updating their
/// session if they're online.
pub async fn set_corp(db: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl runtime::GovernanceEffects, char_id: i64, issuer: i64, corp: i64, roles: [i64; 4], now: i64) -> Result<bool, CallError> {
    let old = membership(db, char_id).await?.0;
    if old == corp { return Ok(false); }
    if is_player_corp(old) {
        pending_kicks::cancel_issued(db, old, char_id).await.map_err(db_err)?;
    }
    let old_members = infinity_storage::dao::characters::members::active_ids(db, old).await.map_err(db_err)?;
    let new_members = infinity_storage::dao::characters::members::active_ids(db, corp).await.map_err(db_err)?;
    let (hq, alliance): (Option<i64>, Option<i64>) = if is_player_corp(corp) {
        registry::headquarters(db, corp).await.map_err(db_err)?
            .map(|row| (row.station_id, row.alliance_id)).unwrap_or_default()
    } else {
        (sde.npc_corporations.get(corp).and_then(|row| row.station_id), None)
    };
    if !registry::set_corp(db, char_id, corp, roles, now).await.map_err(db_err)? {
        return Ok(false);
    }
    if is_player_corp(old) {
        recruitment::remove_departed_recruiter(db, outbox, old, char_id).await?;
    }
    outbox.invalidate_sources(db, &[char_id]).await?;
    if is_player_corp(old) && registry::corporation(db, old).await.map_err(db_err)?.is_some_and(|corporation| !corporation.deleted) && issuer == char_id {
        notifications::voluntary(db, outbox, char_id, old).await?;
    }
    if is_player_corp(old) {
        if let Some(pending) = infinity_storage::dao::corporations::pending_kicks::get(db, old, char_id).await.map_err(db_err)? {
            infinity_storage::dao::corporations::pending_kicks::delete(db, old, char_id).await.map_err(db_err)?;
            pending_kicks::cancel(db, &pending).await.map_err(db_err)?;
        }
    }
    if is_player_corp(old) {
        audit::event(db, char_id, issuer, old, audit::LEFT, now).await?;
    }
    if is_player_corp(corp) {
        audit::event(db, char_id, issuer, corp, audit::JOINED, now).await?;
    }
    let authority = permissions::load(db, char_id).await?.ok_or_else(|| CallError::Internal(anyhow::anyhow!("missing transitioned corporation member")))?;
    let pair = |k: &str, v: Value| Value::tuple([Value::str(k), v]);
    outbox.notify_pilot(
        char_id,
        "__session",
        vec![
            pair("corpid", Value::Int(corp)),
            pair("allianceid", alliance.map(Value::Int).unwrap_or(Value::None)),
            pair("corprole", Value::Int(authority.roles[0])),
            pair("rolesAtAll", Value::Int(authority.roles[0])),
            pair("rolesAtBase", Value::Int(authority.roles[2])),
            pair("rolesAtHQ", Value::Int(authority.roles[1])),
            pair("rolesAtOther", Value::Int(authority.roles[3])),
            pair("corpAccountKey", Value::Int(ACCOUNT_CASH as i64)),
            pair("hqID", hq.map(Value::Int).unwrap_or(Value::None)),
        ],
    );
    let change = Value::dict([("corporationID", Value::tuple([Value::Int(old), Value::Int(corp)]))]);
    for (audience, members) in [(old, &old_members), (corp, &new_members)] {
        for &member in members {
            if member != char_id {
                outbox.notify_pilot(member, "OnCorporationMemberChanged", vec![Value::Int(audience), Value::Int(char_id), change.clone()]);
            }
        }
    }
    outbox.notify_pilot(char_id, "OnCorporationMemberChanged", vec![Value::Int(corp), Value::Int(char_id), change]);
    for (audience, members, delta) in [(old, &old_members, -1), (corp, &new_members, 1)] {
        if is_player_corp(audience) {
            let before = members.len() as i64;
            let args = vec![Value::Int(audience), Value::dict([("memberCount", Value::tuple([Value::Int(before), Value::Int(before + delta)]))])];
            for &member in members {
                if member != char_id { outbox.notify_pilot(member, "OnCorporationChanged", args.clone()); }
            }
            if audience == corp { outbox.notify_pilot(char_id, "OnCorporationChanged", args); }
        }
    }
    Ok(true)
}

/// The NPC corporation of the character's school.
pub async fn school_corp(db: &(impl Executor + ?Sized), sde: &Sde, char_id: i64) -> Result<i64, CallError> {
    let row = registry::school(db, char_id).await.map_err(db_err)?;
    row.school_id.and_then(|id| sde.characters.school(i64::from(id))).and_then(|school| school.corporation_id)
        .or_else(|| sde.characters.schools_for_race(row.race_id).next().and_then(|school| school.corporation_id))
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("no school corporation for {char_id}")))
}


pub async fn leave_inner(db: &(impl Executor + ?Sized), sde: &Sde, outbox: &mut impl runtime::GovernanceEffects, char_id: i64, issuer: i64, now: i64) -> Result<i64, CallError> {
    let (corp, _) = membership(db, char_id).await?;
    if !is_player_corp(corp) {
        return Err(notify_error(messages::CANNOT_LEAVE_NPC_CORP));
    }
    if issuer != char_id {
        notifications::kicked(db, outbox, char_id, corp).await?;
    }
    let school = school_corp(db, sde, char_id).await?;
    set_corp(db, sde, outbox, char_id, issuer, school, [0; 4], now).await?;
    Ok(school)
}


pub async fn registry_members(db: &(impl Executor + ?Sized), corp: i64, filter: registry::MemberFilter, ids: &[i64]) -> Result<Vec<registry::Member>, CallError> {
    registry::members(db, corp, filter, ids, FILETIME_SECOND, FILETIME_UNIX_EPOCH).await.map_err(db_err)
}


/// Employment history rows for the character info window: (corporationID, deleted, startDate).
pub async fn employment_rows(db: &(impl Executor + ?Sized), char_id: i64) -> Result<Vec<Value>, CallError> {
    let rows = registry::employment(db, char_id, FILETIME_SECOND, FILETIME_UNIX_EPOCH).await.map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| keyval([("corporationID", Value::Int(r.corporation_id)), ("deleted", Value::Bool(false)), ("startDate", Value::Int(r.start_date))]))
        .collect())
}

/// The CORP_HEADER line of a player corporation (universe::corporation).
pub async fn corporation_line(db: &(impl Executor + ?Sized), sde: &Sde, corp: i64) -> Result<Option<Vec<Value>>, CallError> {
    let Some(r) = registry::corporation(db, corp).await.map_err(db_err)? else {
        return Ok(None);
    };
    let aggression = infinity_storage::dao::corporations::aggression::get(db, corp).await.map_err(db_err)?
        .ok_or_else(|| notify_error(messages::aggression::INVALID_CORPORATION))?;
    let member_limit = match r.member_limit {
        Some(limit) => limit,
        None => abilities::capacity(db, sde, r.ceo_id.ok_or_else(|| CallError::Internal(anyhow::anyhow!("legacy corporation has no CEO for capacity snapshot")))?, filetime_now()).await?,
    };
    let issued = infinity_storage::dao::corporations::shares::issued_total(db, corp).await.map_err(db_err)?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("corporation share issuance has not been initialized")))?;
    let opt = |v: Option<i64>| v.map(Value::Int).unwrap_or(Value::None);
    let mut line = vec![
        Value::Int(corp),
        Value::unicode(r.name),
        Value::unicode(r.description),
        Value::unicode(r.ticker),
        Value::unicode(r.url),
        Value::Float(r.tax_rate),
        Value::Float(r.lp_tax_rate),
        Value::Float(0.0),
        Value::Int(CORPORATION_TYPE_PLAYER),
        Value::Bool(true),
        Value::Bool(true),
        Value::Int(r.creator_id),
        opt(r.ceo_id),
        Value::Int(r.station_id),
        Value::None,
        opt(r.alliance_id),
        Value::None,
        Value::Int(issued),
        Value::Int(r.member_count),
        Value::Int(member_limit),
        Value::None,
        Value::None,
    ];
    line.extend(r.logo.into_iter().map(opt));
    // Hangar then wallet division names; None for the client's defaults.
    let divisions = r.division_names.unwrap_or_default();
    line.extend((0..CORP_DIVISION_NAME_COUNT).map(|i| divisions.get(i).cloned().flatten().filter(|n| !n.is_empty()).map(Value::unicode).unwrap_or(Value::None)));
    // allowWar represents aggressive-war eligibility; mutual wars need no permit.
    line.extend([Value::Bool(r.deleted), Value::Bool(r.is_recruiting), Value::Bool(aggression.effective(filetime_now())), crate::corps::aggression::wire(aggression), Value::Int(r.created), opt(r.chosen_executor_id), Value::Bool(false)]);
    Ok(Some(line))
}
