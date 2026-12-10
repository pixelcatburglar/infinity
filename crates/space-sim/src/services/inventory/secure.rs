//! Secure cargo-container password policy for `invCacheContainer` and Scoop.
//! Credentials and session grants live in `game.secure_containers` and
//! `game.secure_container_access`. Every inventory ancestry uses this policy;
//! audit containers share these credentials and use their configured action gates.
use {crate::{client::Client}, infinity_storage::{dao::items::{secure_containers as store, parent_locks::{LockRequest, LockStrength}}, Executor}}; use infinity_service::call::{Call, CallError, CallResult, db_err, user_error, notify_error}; use infinity_service::identity::Identity;
use infinity_core::{consts::{GROUP_SECURE_CARGO_CONTAINER, FLAG_CARGO}, messages};
use marshal::Value;
use crate::services::password;
use super::{access::Container, reachability::{Endpoint, Reachability}};

/// Client appConst SCCPasswordTypeGeneral / SCCPasswordTypeConfig.
pub(crate) const GENERAL: i64 = 1;
pub(crate) const CONFIGURATION: i64 = 2;
/// Client menuFunctions.AskNewContainerPassword bounds, in Unicode characters.
const MIN_LENGTH: usize = 3;
const MAX_LENGTH: usize = 16;

pub(crate) fn secure_type(sde: &infinity_sde::Sde, type_id: i32) -> bool {
    matches!(sde.types.get(type_id).and_then(|row| row.group_id), Some(GROUP_SECURE_CARGO_CONTAINER | infinity_core::consts::GROUP_AUDIT_LOG_SECURE_CONTAINER))
}

/// Client dogma.const attributeAnchoringDelay and attributeAnchoringSecurityLevelMax.
const ATTR_ANCHORING_DELAY: i32 = 556;
const ATTR_ANCHORING_SECURITY_MAX: i32 = 1032;

pub(crate) fn anchor_delay(sde: &infinity_sde::Sde, type_id: i32) -> Result<i64, CallError> {
    if !secure_type(sde, type_id) { return Ok(0); }
    let delay = sde.types.get(type_id).and_then(|ty| ty.attribute(ATTR_ANCHORING_DELAY))
        .or_else(|| sde.dogma.attribute(ATTR_ANCHORING_DELAY).and_then(|attribute| attribute.default_value))
        .filter(|value| value.is_finite() && *value > 0.0 && *value <= i64::MAX as f64).ok_or_else(refused)?;
    Ok(delay.ceil() as i64)
}

pub(crate) fn anchoring_allowed(sde: &infinity_sde::Sde, type_id: i32, system: i64, policy_maximum: f64) -> bool {
    let Some(security) = sde.map.system(system).and_then(|row| row.security) else { return false; };
    let maximum = sde.types.get(type_id).and_then(|ty| ty.attribute(ATTR_ANCHORING_SECURITY_MAX))
        .unwrap_or(policy_maximum);
    security.is_finite() && maximum.is_finite() && security <= maximum
}

/// Packaged units cannot carry contents or previously configured protection.
/// Only their first assembly/deployment establishes a known passwordless row.
pub(crate) async fn prepare_deployment(ex: &(impl Executor + ?Sized), item: i64, owner: i64,
    packaged: bool, character: i64, session: i64) -> Result<(), CallError> {
    if packaged { store::initialize(ex, item).await.map_err(db_err) }
    else { check(ex, item, owner, character, Some(session), GENERAL).await }
}
fn refused() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }
pub(super) fn required(which: i64) -> CallError {
    user_error(if which == CONFIGURATION { messages::MSG_SC_CONFIG_PASSWORD_REQUIRED } else { messages::MSG_SC_GENERAL_PASSWORD_REQUIRED }, vec![])
}
fn credential(row: &store::Protection, which: i64) -> Option<&[u8]> {
    if which == GENERAL { row.general.as_deref() } else { row.configuration.as_deref() }
}

async fn verify(value: String, encoded: Vec<u8>) -> Result<bool, CallError> {
    if !(MIN_LENGTH..=MAX_LENGTH).contains(&value.chars().count()) { return Ok(false); }
    password::verify(value, encoded).await
}

/// Fresh credential revision and owner bind every admission; a missing record
/// refuses even a caller who owns the box. The launch/setter owns initialization.
pub(crate) async fn check(ex: &(impl Executor + ?Sized), item: i64, owner: i64, character: i64, session: Option<i64>, which: i64) -> Result<(), CallError> {
    let row = store::get(ex, item).await.map_err(db_err)?.ok_or_else(|| required(which))?;
    let Some(encoded) = credential(&row, which) else { return Ok(()); };
    if !password::encoded_valid(encoded) { return Err(required(which)); }
    let session = session.ok_or_else(|| required(which))?;
    if !store::admitted(ex, item, character, session, owner, which, row.revision).await.map_err(db_err)? { return Err(required(which)); }
    Ok(())
}

/// Personal ownership or current corporation equipment-configuration authority.
pub(crate) async fn administration(ex: &(impl Executor + ?Sized), item: &infinity_storage::dao::items::loading::Item, character: i64) -> Result<(), CallError> {
    if item.owner_id == character { return Ok(()); }
    let authority = infinity_service::corporation::load(ex, character).await?.filter(|a| a.corporation == item.owner_id).ok_or_else(refused)?;
    if infinity_service::corporation::allows(&authority, item.owner_id, infinity_core::consts::containers::ROLE_EQUIPMENT_CONFIG) { return Ok(()); }
    Err(user_error(messages::MSG_PERMISSION_DENIED_NEED_EQUIP_ROLE, vec![("corp".into(), Value::tuple([Value::Int(infinity_core::consts::containers::OWNER_TOKEN), Value::Int(item.owner_id)]))]))
}

/// Open/read/take uses bit 1 only for audit containers. Unknown protection fails closed.
pub(crate) async fn check_open(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, item: i64, owner: i64, character: i64, session: Option<i64>) -> Result<(), CallError> {
    let ty = infinity_storage::dao::items::inventory::type_id(ex, item).await.map_err(db_err)?.ok_or_else(refused)?;
    if super::audit::is_audit(sde, ty) {
        let row = store::get(ex, item).await.map_err(db_err)?.ok_or_else(|| required(GENERAL))?;
        if row.config_flags & infinity_core::consts::containers::PASSWORD_OPEN == 0 { return Ok(()); }
    }
    check(ex, item, owner, character, session, GENERAL).await
}

/// Scoop's optional credential enters the same revision-bound authority, but
/// its retry message is the one consumed by menusvc.RealScoop.
pub(crate) async fn scoop(c: &Client, item: i64, password: Option<String>) -> Result<(), CallError> {
    let result = async {
        if let Some(password) = password { enter(c, item, GENERAL, password).await?; }
        let owner = owner(&c.db, item).await?;
        check_open(&c.db, &c.sde, item, owner, c.session.int("charid").unwrap_or(0), Some(c.session.sid)).await
    }.await;
    result.map_err(|error| match error { CallError::User { .. } => user_error(messages::MSG_SHP_SCOOP_SECURE_CC, vec![]), other => other })
}

async fn enter(c: &Client, item: i64, which: i64, password: String) -> Result<(), CallError> {
    let row = store::get(&c.db, item).await.map_err(db_err)?.ok_or_else(|| required(which))?;
    let encoded = credential(&row, which).ok_or_else(|| required(which))?.to_vec();
    let accepted = verify(password, encoded).await?;
    let character = c.session.int("charid").ok_or_else(refused)?;
    let session = c.session.sid;
    let sde = c.sde.clone();
    c.db.transaction(|tx, _: &mut crate::db::outbox::Outbox| {
        let row = row.clone(); let sde = sde.clone();
        Box::pin(async move {
            let actual = store::get(tx, item).await.map_err(db_err)?.ok_or_else(|| required(which))?;
            if actual.revision != row.revision { return Err(required(which)); }
            let owner = owner(tx, item).await?;
            let target = infinity_service::items::load_items(tx, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(item)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
            super::audit::record(tx, &sde, &target, character, infinity_core::consts::containers::ENTER_PASSWORD, accepted, which, 0).await?;
            if accepted { store::grant(tx, item, character, session, owner, which, row.revision).await.map_err(db_err)?; }
            Ok(())
        })
    }, |(), _| async { Ok(()) }).await?;
    if accepted { Ok(()) } else { Err(required(which)) }
}

async fn owner(ex: &(impl Executor + ?Sized), item: i64) -> Result<i64, CallError> {
    infinity_storage::dao::items::loading::load_items(ex, infinity_storage::dao::items::loading::ItemQuery::Id(item)).await.map_err(db_err)?
        .into_iter().next().map(|row| row.owner_id).ok_or_else(refused)
}

pub(super) async fn rpc(c: &Client, call: &Call<'_>, container: &Container) -> CallResult {
    let Container::Item(bound) = container else { return Err(refused()) };
    let which = call.args.first().and_then(Value::as_int).filter(|kind| matches!(*kind, GENERAL | CONFIGURATION)).ok_or_else(refused)?;
    let identity = Identity::from_session(&c.session);
    let rows = infinity_storage::dao::items::deliveries::ancestry_many(&c.db, &[*bound]).await.map_err(db_err)?;
    let mut candidates = Vec::new();
    for row in &rows {
        if secure_type(&c.sde, row.ancestor.type_id) && (which == GENERAL || row.ancestor.item_id == *bound) {
            candidates.push(&row.ancestor);
        }
    }
    let mut target = candidates.first().copied().ok_or_else(refused)?;
    // The client retries the original nested inventory, not the protecting
    // ancestor. Resolve the first unmet general gate on that same lineage.
    if call.method == "EnterPassword" && which == GENERAL {
        for candidate in candidates {
            let admission = if candidate.item_id == *bound {
                check(&c.db, candidate.item_id, candidate.owner_id, identity.char_id, Some(c.session.sid), which).await
            } else {
                check_open(&c.db, &c.sde, candidate.item_id, candidate.owner_id, identity.char_id, Some(c.session.sid)).await
            };
            match admission {
                Err(CallError::User { .. }) => { target = candidate; break; }
                Err(error) => return Err(error),
                Ok(()) => {}
            }
        }
    }
    let endpoint = Endpoint { location: *bound, flag: FLAG_CARGO };
    let mut reach = Reachability::capture(&identity, &c.db, &c.world, identity.system_id, &[endpoint]).await?;
    reach.password_endpoint();
    reach.check(&c.db, &c.sde, endpoint).await?;
    let item = target.item_id;
    match call.method {
        "EnterPassword" if call.args.len() == 2 => {
            let password = call.args[1].as_text().ok_or_else(refused)?.into_owned();
            enter(c, item, which, password).await?;
            Ok(Value::None)
        }
        "HasExistingPasswordSet" | "SetPassword" => {
            // An absent protection row is unknown, including for the owner.
            // Only creation of a new packaged unit establishes initial state.
            if item != *bound { return Err(refused()); }
            let target_item = infinity_service::items::load_items(&c.db, &c.sde, infinity_storage::dao::items::loading::ItemQuery::Id(item)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
            administration(&c.db, &target_item, identity.char_id).await?;
            if call.method == "HasExistingPasswordSet" && call.args.len() != 1 { return Err(refused()); }
            let new_hash = if call.method == "SetPassword" {
                if call.args.len() != 3 { return Err(refused()); }
                let new = call.args[2].as_text().ok_or_else(refused)?.into_owned();
                if !(MIN_LENGTH..=MAX_LENGTH).contains(&new.chars().count()) { return Err(refused()); }
                Some(password::hash(new).await?)
            } else { None };
            let old = call.args.get(1).and_then(Value::as_text).map(|value| value.into_owned());
            let before = store::get(&c.db, item).await.map_err(db_err)?.ok_or_else(|| required(which))?;
            if call.method == "SetPassword" && which == GENERAL
                && before.configuration.is_some() {
                check(&c.db, item, target.owner_id, identity.char_id, Some(c.session.sid), CONFIGURATION).await?;
            }
            if let Some(encoded) = credential(&before, which) {
                if new_hash.is_some() && !verify(old.ok_or_else(|| required(which))?, encoded.to_vec()).await? {
                    let sde = c.sde.clone(); let target_item = target_item.clone();
                    c.db.transaction(|tx, _: &mut crate::db::outbox::Outbox| {
                        let sde = sde.clone(); let target_item = target_item.clone();
                        Box::pin(async move { super::audit::record(tx, &sde, &target_item, identity.char_id, infinity_core::consts::containers::ENTER_PASSWORD, false, which, 0).await })
                    }, |(), _| async { Ok(()) }).await?;
                    return Err(required(which));
                }
            }
            let session = c.session.sid;
            let sde = c.sde.clone();
            c.db.transaction(|tx, _: &mut crate::db::outbox::Outbox| {
                let before = before.clone(); let new_hash = new_hash.clone(); let reach = reach.clone(); let sde = sde.clone();
                Box::pin(async move {
                    let requests = [LockRequest { item_id: item, strength: LockStrength::Update }];
                    let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
                    let actual = infinity_service::items::load_items(tx, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(item)).await.map_err(db_err)?.pop().ok_or_else(refused)?;
                    if locks.row(item).is_none() { return Err(refused()); }
                    administration(tx, &actual, identity.char_id).await?;
                    reach.check(tx, &sde, endpoint).await?;
                    let row = store::get(tx, item).await.map_err(db_err)?.ok_or_else(refused)?;
                    if before.revision != row.revision { return Err(required(which)); }
                    if let Some(encoded) = new_hash {
                        if !store::set(tx, item, row.revision, which, &encoded).await.map_err(db_err)? { return Err(required(which)); }
                        store::grant(tx, item, identity.char_id, session, actual.owner_id, which, row.revision + 1).await.map_err(db_err)?;
                        super::audit::record(tx, &sde, &actual, identity.char_id, infinity_core::consts::containers::SET_PASSWORD, true, which, 0).await?;
                        Ok(Value::None)
                    } else { Ok(Value::Bool(credential(&row, which).is_some())) }
                })
            }, |value, _| async move { Ok(value) }).await
        }
        _ => Err(refused()),
    }
}

#[cfg(all(test, feature = "tests-inventory"))]
#[path = "secure/alsc_tests.rs"]
mod alsc_tests;
