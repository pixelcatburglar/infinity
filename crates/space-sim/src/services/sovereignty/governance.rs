//! Corporation alliance changes and atomic Hub neutralization.
//! The complete corporation-owned set is prepared before locks and rechecked in
//! the membership transaction. The market guard fences physical owner writes.
use {infinity_storage::{dao::sovereignty::{capture, policy as policy_dao, structures, systems}, Executor}, crate::{db::outbox::Outbox, lua::{self, content::{OwnedAdmission, PinnedPolicy, PolicyPlan}}, space::World}}; use infinity_service::call::{db_err, CallError};
use super::{lifecycle, notifications, policy, stale_error as stale, CapitalPublication, CommittedPublication};

pub(crate) enum PreparedAllianceChange {
    NoOwnershipChange,
    OwnershipChange { hubs: Vec<structures::HubRow>, targets: Vec<capture::CaptureRow>, owned: Vec<systems::SystemRow>, expected: policy_dao::PolicyRow, plan: PolicyPlan, pin: PinnedPolicy, skyhooks: Vec<crate::services::skyhooks::transitions::Prepared> },
}

pub enum AdmittedAllianceChange {
    NoOwnershipChange,
    OwnershipChange { hubs: Vec<structures::HubRow>, targets: Vec<capture::CaptureRow>, owned: Vec<systems::SystemRow>, expected: policy_dao::PolicyRow, plan: PolicyPlan, admission: OwnedAdmission, actor: Option<i64>, neutral_owner: i64, skyhooks: Vec<crate::services::skyhooks::transitions::Prepared>, sde: std::sync::Arc<infinity_sde::Sde> },
}


/// This performs all Lua evaluation and dependency reads before any locks.
pub(crate) async fn prepare(ex: &(impl Executor + ?Sized), corporation: i64, now: i64) -> Result<PreparedAllianceChange, CallError> {
    let systems = systems::for_corporation(ex, corporation).await.map_err(db_err)?;
    if systems.is_empty() { return Ok(PreparedAllianceChange::NoOwnershipChange); }
    let alliance = systems[0].alliance_id.ok_or_else(|| db_err(anyhow::anyhow!("claimed Hub has no alliance")))?;
    if systems.iter().any(|row| row.alliance_id != Some(alliance)) {
        return Err(db_err(anyhow::anyhow!("corporation Hub claims disagree on alliance")));
    }
    let mut hubs = Vec::with_capacity(systems.len());
    let mut targets = Vec::with_capacity(systems.len());
    let mut skyhooks = Vec::with_capacity(systems.len());
    for row in &systems {
        skyhooks.push(crate::services::skyhooks::transitions::prepare(ex, row.system_id).await?);
        let mut snapshots = structures::snapshots(ex, Some(row.system_id), None).await.map_err(db_err)?;
        if snapshots.len() != 1 || snapshots[0].system != *row {
            if systems::read(ex, row.system_id).await.map_err(db_err)?.as_ref() != Some(row) { return Err(stale()); }
            return Err(db_err(anyhow::anyhow!("claimed Hub snapshot is missing")));
        }
        let hub = snapshots.remove(0);
        let target = match capture::read(ex, hub.structure.item_id).await.map_err(db_err)? {
            Some(target) => target,
            None => {
                if systems::read(ex, row.system_id).await.map_err(db_err)?.as_ref() != Some(row) { return Err(stale()); }
                return Err(db_err(anyhow::anyhow!("claimed Hub capture target is missing")));
            }
        };
        targets.push(target);
        hubs.push(hub);
    }
    let identities: Vec<_> = hubs.iter().map(|hub| (hub.structure.content_namespace.as_str(), hub.structure.content_version.as_str()))
        .chain(targets.iter().map(|target| (target.content_namespace.as_str(), target.content_version.as_str()))).collect();
    super::validate_retained(&identities)?;
    let owned = systems::for_alliance(ex, alliance).await.map_err(db_err)?;
    let expected = policy_dao::read(ex, alliance).await.map_err(db_err)?
        .ok_or_else(|| db_err(anyhow::anyhow!("claimed Hub policy missing")))?;
    let pin = lua::content_policy("sovereignty")?;
    let remaining: Vec<_> = owned.iter().filter(|row| !systems.iter().any(|lost| lost.system_id == row.system_id)).cloned().collect();
    let plan = PolicyPlan::Council(pin.council("ownership", &expected, &remaining, None, None, now)?);
    Ok(PreparedAllianceChange::OwnershipChange { hubs, targets, owned, expected, plan, pin, skyhooks })
}

pub(crate) fn admit(world: &World, prepared: PreparedAllianceChange, actor: Option<i64>) -> Result<AdmittedAllianceChange, CallError> {
    match prepared {
        PreparedAllianceChange::NoOwnershipChange => Ok(AdmittedAllianceChange::NoOwnershipChange),
        PreparedAllianceChange::OwnershipChange { hubs, targets, owned, expected, plan, pin, skyhooks } => {
            if !crate::space::sovereignty::is_ready(world) { return Err(stale()); }
            let admission = lua::admit_content(&pin)?;
            Ok(AdmittedAllianceChange::OwnershipChange { hubs, targets, owned, expected, plan, admission, actor, neutral_owner: world.sde().sovereignty.hub().deploy.default_owner, skyhooks, sde: world.sde().clone() })
        }
    }
}

/// Called inside the existing organization transaction after canonical admission.
pub(crate) async fn apply<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, corporation: i64, now: i64, admitted: &AdmittedAllianceChange) -> Result<(), CallError> {
    let current = systems::for_corporation(ex, corporation).await.map_err(db_err)?;
    match admitted {
        AdmittedAllianceChange::NoOwnershipChange => if !current.is_empty() { return Err(stale()); },
        AdmittedAllianceChange::OwnershipChange { hubs, targets, owned, expected, plan, admission, actor, neutral_owner, skyhooks, sde } => {
            if current != hubs.iter().map(|hub| hub.system.clone()).collect::<Vec<_>>() { return Err(stale()); }
            let locked_policy = policy_dao::lock(ex, expected.alliance_id).await.map_err(db_err)?;
            if locked_policy != *expected || systems::for_alliance(ex, expected.alliance_id).await.map_err(db_err)? != *owned { return Err(stale()); }
            let workforce = crate::services::skyhooks::transitions::prelock_all(ex, skyhooks).await?;
            for hub in hubs {
                if systems::lock(ex, hub.system.system_id).await.map_err(db_err)? != hub.system { return Err(stale()); }
            }
            for boundary in skyhooks { crate::services::skyhooks::transitions::apply(ex, outbox, boundary, now).await?; }
            let updated_policy = policy::apply(ex, expected, plan, now).await?;
            let mut publications = Vec::with_capacity(hubs.len());
            for (hub, prepared_target) in hubs.iter().zip(targets) {
                let actual = structures::snapshots(ex, Some(hub.system.system_id), None).await.map_err(db_err)?;
                if actual.as_slice() != std::slice::from_ref(hub) { return Err(stale()); }
                let target = capture::read(ex, hub.structure.item_id).await.map_err(db_err)?.ok_or_else(stale)?;
                if target.content_namespace != prepared_target.content_namespace || target.content_version != prepared_target.content_version { return Err(stale()); }
                let key = format!("alliance-change:{}:{}", hub.structure.item_id, hub.system.revision);
                super::campaigns::cancel(ex, outbox, hub.structure.item_id, now).await?;
                let result = lifecycle::neutralize_locked(ex, hub, &target, *neutral_owner, admission.policy(), now, *actor, &key).await?;
                let after = result.publication.hub.clone();
                notifications::transition(ex, outbox, &notifications::HubTransition {
                    history: result.history, before: Some(hub.clone()), after,
                    capital: (updated_policy != *expected && expected.current_capital_system == Some(hub.system.system_id)).then(|| (expected.clone(), updated_policy.clone())), destruct_deadline: None,
                }).await?;
                publications.push(result.publication);
            }
            skyhooks.first().ok_or_else(stale)?.reconcile(ex, outbox, workforce, sde).await?;
            outbox.sovereignty(CommittedPublication { hubs: publications, capitals: vec![CapitalPublication::new(updated_policy, expected)], ..Default::default() });
        }
    }
    Ok(())
}

/// Final membership departure uses the same committed capital publication after
/// the normal Hub lifecycle has neutralized every claim and cancelled its jobs.
pub(crate) async fn close_empty<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, alliance: i64) -> Result<(), CallError> {
    if !systems::for_alliance(ex, alliance).await.map_err(db_err)?.is_empty() { return Err(stale()); }
    if policy_dao::read(ex, alliance).await.map_err(db_err)?.is_none() { return Ok(()); }
    let mut current = policy_dao::lock(ex, alliance).await.map_err(db_err)?;
    if !policy_dao::retire_empty(ex, alliance, current.revision).await.map_err(db_err)? { return Err(stale()); }
    crate::scheduler::cancel(ex, &super::jobs::policy_id(alliance)).await.map_err(db_err)?;
    crate::scheduler::cancel(ex, &super::windows::id(alliance)).await.map_err(db_err)?;
    let previous = current.clone();
    current.current_capital_system = None;
    current.capital_change_not_before = None;
    current.pending_capital_system = None;
    current.pending_capital_epoch = None;
    current.pending_effective_at = None;
    current.pending_content_version = None;
    current.pending_prime_hour = None;
    current.prime_valid_after = None;
    current.prime_content_version = None;
    current.revision += 1;
    outbox.sovereignty(CommittedPublication { capitals: vec![CapitalPublication::new(current, &previous)], ..Default::default() });
    Ok(())
}
