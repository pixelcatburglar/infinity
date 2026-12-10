//! Alliance capital and prime RPC/job transactions over the one policy row.
//! Mirrors all_cso.py; live executor authority, claim epochs and authored deadlines
//! are rechecked under canonical organization/policy/system locks. No campaigns.
use infinity_storage::dao::{alliances, corporations::registry, sovereignty::{policy as dao, systems}};
use infinity_service::{call::{db_err, notify_error, CallError}, identity::Identity};
use infinity_core::{messages, time::filetime_now};
use crate::{db::outbox::{dispatch_world, Outbox}, lua, services::sovereignty::{CapitalPublication, CommittedPublication, Resources}};
use marshal::Value;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Action { PrimeInfo, Select(i64), Cancel, Prime(i64), Advance }
impl Action {
    fn writes(self) -> bool { matches!(self, Self::Select(_) | Self::Cancel | Self::Prime(_)) }
}
fn refused() -> CallError { notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION) }

pub(crate) async fn run(resources: &Resources, identity: Option<Identity>, alliance: i64, action: Action, now: i64) -> Result<Value, CallError> {
    if action.writes() && identity.is_none() { return Err(refused()); }
    if matches!(action, Action::PrimeInfo) {
        let actor = identity.ok_or_else(refused)?;
        if infinity_storage::dao::characters::members::organization(&resources.db, actor.char_id).await.map_err(db_err)?
            .is_none_or(|org| org.alliance_id != Some(alliance)) { return Err(refused()); }
        advance_if_due(resources, alliance).await?;
        let row = dao::read(&resources.db, alliance).await.map_err(db_err)?.unwrap_or_else(|| dao::PolicyRow { alliance_id: alliance, ..Default::default() });
        let pin = lua::content_policy("sovereignty")?;
        return Ok(super::super::wire::prime(&row, pin.initial_prime()?));
    }
    settle(resources, identity, alliance, action, now).await
}

async fn settle(resources: &Resources, identity: Option<Identity>, alliance: i64, action: Action, now: i64) -> Result<Value, CallError> {
    loop {
        match once(resources, identity, alliance, action, now).await {
            Err(error) if super::super::is_stale(&error) => continue,
            result => return result,
        }
    }
}

async fn once(resources: &Resources, identity: Option<Identity>, alliance: i64, action: Action, now: i64) -> Result<Value, CallError> {
    let expected = dao::read(&resources.db, alliance).await.map_err(db_err)?.unwrap_or_else(|| dao::PolicyRow { alliance_id: alliance, ..Default::default() });
    let owned = systems::for_alliance(&resources.db, alliance).await.map_err(db_err)?;
    // Each obligation advances with its original package. A later reload cannot
    // change a previously promised deadline or the appointment cooldown.
    let current = if matches!(action, Action::Advance) {
        let Some(version) = expected.pending_content_version.as_ref().or(expected.prime_content_version.as_ref()) else { return Ok(Value::None); };
        lua::retained_content("sovereignty", version)?
    } else { lua::content_policy("sovereignty")? };
    let mut next = expected.clone();
    for (operation, version) in [("advance_capital", &expected.pending_content_version), ("advance_prime", &expected.prime_content_version)] {
        if let Some(version) = version {
            let retained = lua::retained_content("sovereignty", version)?;
            next = retained.council(operation, &next, &owned, None, None, now)?;
        }
    }
    let operation = match action {
        Action::Select(system) => {
            if !owned.iter().any(|row| row.system_id == system && row.hub_item_id.is_some()) { return Err(refused()); }
            Some(("select", Some(system), None))
        }
        Action::Cancel => Some(("cancel", None, None)),
        Action::Prime(hour) => {
            let (min, max) = current.prime_bounds()?;
            if hour < min || hour > max { return Err(refused()); }
            Some(("prime", None, Some(hour)))
        }
        _ => None,
    };
    if let Some((operation, system, hour)) = operation {
        next = current.council(operation, &next, &owned, system, hour, now)?;
    }
    let _admission = if action.writes() { Some(lua::admit_content(&current)?) } else { None };
    let frozen = std::sync::Arc::new((expected, lua::content::PolicyPlan::Council(next), owned));
    let world = resources.world.clone();
    resources.db.transaction(|tx, outbox: &mut Outbox| {
        let frozen = frozen.clone();
        Box::pin(async move {
            let (expected, next, owned) = &*frozen;
            let corps = identity.map(|actor| vec![actor.corp_id]).unwrap_or_default();
            let characters = identity.map(|actor| vec![actor.char_id]).unwrap_or_default();
            if !registry::lock_admission(tx, &[alliance], &corps, &characters).await.map_err(db_err)? { return Err(super::super::stale_error()); }
            if let Some(actor) = identity {
                infinity_social::alliances::admission::director(tx, &actor, alliance).await?;
            }
            if !alliances::exists(tx, alliance).await.map_err(db_err)? { return Err(refused()); }
            let locked = dao::lock(tx, alliance).await.map_err(db_err)?;
            if locked != *expected || systems::for_alliance(tx, alliance).await.map_err(db_err)? != *owned { return Err(super::super::stale_error()); }
            for system in owned { if systems::lock(tx, system.system_id).await.map_err(db_err)? != *system { return Err(super::super::stale_error()); } }
            let row = super::apply(tx, expected, next, now).await?;
            if row != *expected {
                super::super::notifications::capital(tx, outbox, expected, &row, identity.map_or(infinity_core::consts::OWNER_SCC, |actor| actor.char_id)).await?;
                outbox.sovereignty(CommittedPublication { capitals: vec![CapitalPublication::new(row.clone(), expected)], ..Default::default() });
            }
            Ok(Value::None)
        })
    }, |value, outbox| async move { dispatch_world(value, outbox, &world) }).await
}

pub(crate) async fn advance(resources: &Resources, alliance: i64) -> Result<(), CallError> {
    run(resources, None, alliance, Action::Advance, filetime_now()).await.map(|_| ())
}

/// Public social reads need only settle an existing due obligation; never create
/// a selection merely because the alliance happens to own a singleton.
pub(crate) async fn advance_if_due(resources: &Resources, alliance: i64) -> Result<(), CallError> {
    if !lua::enabled() { return Ok(()); }
    let now = filetime_now();
    let row = dao::read(&resources.db, alliance).await.map_err(db_err)?;
    if row.is_some_and(|row| [row.pending_effective_at, row.prime_valid_after].into_iter().flatten().any(|due| due <= now)) {
        settle(resources, None, alliance, Action::Advance, now).await?;
    }
    Ok(())
}
