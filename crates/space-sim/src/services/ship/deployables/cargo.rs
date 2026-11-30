//! The complete cargo plan one depot terminal freezes, spawns and applies.
//! Scoop carries every child into a nearby persistent can; destruction rolls
//! one deterministic draw per child against the SDE loot-drop percentage;
//! natural expiry destroys the whole subtree without a can. The can is an
//! ordinary persistent cargo container: it has no depot behaviour, never
//! carries a field, is refused by the classic scoop route and lives exactly
//! the retained policy's `can_lifetime_seconds` from its frozen birth.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use {infinity_storage::dao::items::{creation, inventory, loading::{Item, ItemQuery}, space_items::{self, SpaceItem}}, crate::{db::{outbox::Outbox, Transaction}, space::system::Lifecycle}}; use infinity_service::call::{db_err, CallError}; use infinity_service::items::load_items;
use super::terminal::{TerminalFact, unknown};

/// Durable lifecycle kind of the ejected can: not a depot and never a field.
pub(crate) const KIND_DEPOT_CONTAINER: &str = "mobile_depot_container";
/// The canonical cargo-container type one ejected subtree lands in.
const TYPE_EJECTED_CAN: i32 = infinity_core::consts::TYPE_CARGO_CONTAINER;
/// Contents land under flag 0 exactly like the upstream eject.
const EJECTED_FLAG: i32 = 0;

/// One immutable child disposition inside a depot terminal fact. The frozen
/// owner, type, flag and quantity are the retry proof: an executor replays
/// only these exact rows and refuses a subtree that no longer matches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TerminalCargoLine {
    pub item_id: i64,
    pub type_id: i64,
    pub owner_id: i64,
    /// The node's frozen parent: the depot root for a top-level child, the
    /// containing box for a deeper one. Execution verifies it verbatim so a
    /// re-parented node breaks the proof instead of being flattened.
    pub location_id: i64,
    pub flag_id: i64,
    pub quantity: i64,
    pub singleton: bool,
    /// `true` carries this node into the spawned can. Only top-level lines (with
    /// `location_id == fact.item_id`) are physically moved; deeper survivors
    /// ride their parent's intact subtree.
    pub to_can: bool,
}

/// The can the terminal spawns when `to_can` children exist. Its durable
/// deployment identity and lifetime are frozen before the first write; the
/// executing transaction supplies the birth and expiry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TerminalCanPlan {
    pub type_id: i64,
    pub owner_id: i64,
    pub position: [f64; 3],
    pub deployment_id: i64,
    /// The retained policy lifetime in seconds. The birth and expiry are
    /// stamped by the executing transaction's own clock; `born_at` is never
    /// the prepare time, so a delayed execute never eats visible lifetime.
    pub lifetime_seconds: i64,
}

/// Deterministic per-child destruction draw. The frozen fact carries the
/// result; this only spreads the subtree ids across the SDE percentage.
fn drop_draw(deployment_id: i64, operation: i64, item_id: i64) -> i64 {
    let mixed = (item_id ^ deployment_id.rotate_left(21) ^ operation.rotate_left(37))
        .wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64);
    ((mixed as u64) % 100) as i64
}

/// Freeze the complete child disposition for one terminal kind. Depot roots
/// split by kind: `Scoop` carries all, `Expired` destroys all and `Destroyed`
/// rolls each child once against the SDE loot-drop percentage. Any other root
/// (including the can itself) destroys every child on every terminal.
pub(super) fn plan(children: &[Item], root: i64, terminal_kind: &str, loot_drop_percent: i64, deployment_id: i64, operation: i64) -> Option<Vec<TerminalCargoLine>> {
    let by_id: std::collections::HashMap<i64, &Item> = children.iter().map(|item| (item.item_id, item)).collect();
    children.iter().map(|item| {
        // The destruction draw belongs to the top-level child: a surviving box
        // carries its whole subtree, a destroyed one loses it wholesale.
        let mut top = item;
        for _ in 0..children.len() {
            if top.location_id == root { break; }
            top = by_id.get(&top.location_id).copied()?;
        }
        if top.location_id != root { return None; }
        let to_can = match terminal_kind {
            super::terminal::SCOOP => true,
            super::terminal::DESTROYED => drop_draw(deployment_id, operation, top.item_id) < loot_drop_percent,
            _ => false,
        };
        Some(TerminalCargoLine {
            item_id: item.item_id, type_id: i64::from(item.type_id), owner_id: item.owner_id,
            location_id: item.location_id, flag_id: i64::from(item.flag_id), quantity: item.quantity, singleton: item.singleton, to_can,
        })
    }).collect()
}

/// Whether a live child row still matches its frozen plan line.
pub(super) fn line_matches(line: &TerminalCargoLine, item: &Item) -> bool {
    item.item_id == line.item_id && i64::from(item.type_id) == line.type_id && item.owner_id == line.owner_id
        && item.location_id == line.location_id && i64::from(item.flag_id) == line.flag_id
        && item.quantity == line.quantity && item.singleton == line.singleton
}

/// Spawn the frozen can inside the terminal transaction: the positioned item,
/// its lifecycle row and its expiry wakeup land in one commit. Returns the
/// new durable `game.items` id; the actor admission follows the commit. The
/// decay column keeps the frozen lifetime so the row's deadline arithmetic
/// stays self-evident.
pub(super) async fn spawn_can(
    tx: &Transaction<'_>, can: &TerminalCanPlan, system_id: i64, policy_namespace: &str, policy_version: &str,
) -> Result<i64, CallError> {
    let unknown = || CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown"));
    // The birth belongs to the committing transaction, never to prepare: the
    // frozen plan carries the lifetime, this transaction stamps it once.
    let born_at = infinity_core::time::filetime_now();
    let expires_at = born_at.checked_add(can.lifetime_seconds.checked_mul(infinity_core::consts::FILETIME_SECOND).ok_or_else(unknown)?).ok_or_else(unknown)?;
    if can.lifetime_seconds <= 0 { return Err(unknown()); }
    let type_id = i32::try_from(can.type_id).map_err(|_| unknown())?;
    let item_id = creation::positioned(tx, type_id, can.owner_id, system_id, can.position).await.map_err(db_err)?;
    create_root(tx, item_id, can.deployment_id, KIND_DEPOT_CONTAINER, system_id, born_at, expires_at,
        can.lifetime_seconds, policy_namespace, policy_version, 0).await?;
    Ok(item_id)
}

/// Attach one real positioned singleton to the shared lifecycle and expiry runner.
pub(in crate::services::ship) async fn create_root(
    tx: &Transaction<'_>, item_id: i64, deployment_id: i64, kind: &str, system_id: i64,
    born_at: i64, expires_at: i64, decay_seconds: i64, policy_namespace: &str, policy_version: &str, anchor_delay_ms: i64,
) -> Result<SpaceItem, CallError> {
    if expires_at <= born_at || decay_seconds <= 0 { return Err(unknown()); }
    let row = SpaceItem {
        item_id, deployment_id, kind: kind.into(), phase: if anchor_delay_ms > 0 { super::PHASE_UNANCHORED } else { super::PHASE_ACTIVE }.into(),
        deployed_at: born_at, phase_started_at: born_at, phase_ready_at: born_at,
        expires_at, last_interaction_at: born_at,
        revision: 0, terminal_epoch: 0, policy_namespace: policy_namespace.into(), policy_version: policy_version.into(),
        pending_terminal: None, field_radius_m: 0.0, anchor_delay_ms, decay_seconds,
    };
    if !space_items::insert(tx, &row).await.map_err(db_err)? { return Err(unknown()); }
    let job = infinity_storage::jobs::Job {
        id: super::jobs::expiry_id(deployment_id, expires_at),
        kind: super::jobs::LIFECYCLE_KIND.into(),
        due_at: expires_at,
        payload: serde_json::to_string(&super::jobs::LifecycleJob {
            item_id, deployment_id, operation: 0, epoch: 0, location_id: system_id,
        }).map_err(|error| CallError::Internal(error.into()))?,
    };
    if infinity_storage::dao::jobs::ensure_once(tx, &job, born_at).await.map_err(db_err)? != 1 { return Err(unknown()); }
    Ok(row)
}

/// Move one frozen child into the spawned can under flag 0, keeping its
/// owner, singleton and quantity. A miss means the row no longer matches the
/// fact's frozen metadata; the whole terminal stays unresolved.
pub(super) async fn move_to_can(tx: &Transaction<'_>, can_item_id: i64, item: &Item) -> Result<(), CallError> {
    if !inventory::move_item(tx, item, can_item_id, EJECTED_FLAG, item.owner_id, item.singleton).await.map_err(db_err)? {
        return Err(CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown")));
    }
    Ok(())
}

/// Admit the spawned can into the actor after its terminal committed. The
/// canonical committed receipt (not the caller's reservation, which never
/// carries the frozen plan) names the can deployment; the durable row and
/// confirmed law inputs are verified before the one actor turn publishes the
/// ball, deployment, condition and law in that order. A missing row or actor
/// leaves the can purely durable until cold loading; never a second spawn.
pub(crate) async fn admit_can(
    db: &crate::db::Db, world: &Arc<crate::space::World>, sde: &Arc<infinity_sde::Sde>, fact: &super::terminal::TerminalFact,
) -> Result<bool, CallError> {
    let unknown = || CallError::Internal(anyhow::anyhow!("deployable terminal outcome is unknown"));
    let Some(receipt) = space_items::receipt(db, fact.deployment_id).await.map_err(db_err)? else { return Ok(false) };
    let can = receipt.cargo_evidence.as_ref().and_then(|evidence| evidence.get("can")).cloned().unwrap_or(serde_json::Value::Null);
    let Some(can): Option<TerminalCanPlan> = serde_json::from_value(can).map_err(|_| unknown())? else { return Ok(true) };
    let Some(state) = space_items::by_deployment(db, can.deployment_id).await.map_err(db_err)? else {
        let Some(terminal) = space_items::receipt(db, can.deployment_id).await.map_err(db_err)? else { return Ok(false) };
        if let Some(evidence) = &terminal.cargo_evidence {
            let lines: Vec<TerminalCargoLine> = serde_json::from_value(evidence.get("cargo").cloned().ok_or_else(unknown)?).map_err(|_| unknown())?;
            let replacement: Option<TerminalCanPlan> = serde_json::from_value(evidence.get("can").cloned().ok_or_else(unknown)?).map_err(|_| unknown())?;
            if replacement.is_some() || lines.iter().any(|line| line.to_can) { return Ok(false); }
        }
        return Ok(terminal.item_id > 0 && terminal.deployment_id == can.deployment_id
            && terminal.format_version == space_items::TERMINAL_FORMAT_VERSION
            && terminal.type_id == can.type_id && terminal.source_owner_id == can.owner_id
            && terminal.source_location_id == fact.source_location_id && terminal.source_flag_id == 0
            && terminal.policy_namespace == fact.policy_namespace && terminal.policy_version == fact.policy_version
            && terminal.destination_owner_id.is_none() && terminal.destination_location_id.is_none()
            && terminal.destination_flag_id.is_none() && terminal.actor_character_id.is_none()
            && match terminal.terminal_kind.as_str() {
                super::terminal::EXPIRED => terminal.expected_expires_at.is_some_and(|expiry| expiry <= terminal.occurred_at),
                super::terminal::DESTROYED => terminal.expected_expires_at.is_none(),
                _ => false,
            });
    };
    if state.item_id <= 0 || state.kind != KIND_DEPOT_CONTAINER || state.phase != super::PHASE_ACTIVE
        || state.pending_terminal.is_some() || state.expires_at <= infinity_core::time::filetime_now()
        || state.deployment_id != can.deployment_id || state.decay_seconds != can.lifetime_seconds || state.decay_seconds <= 0 {
        return Ok(false);
    }
    let item = infinity_service::items::load_items(db, sde, ItemQuery::Id(state.item_id)).await.map_err(db_err)?.into_iter().next();
    let Some(item) = item else { return Ok(false) };
    if item.owner_id != can.owner_id || i64::from(item.type_id) != can.type_id || item.location_id != fact.source_location_id
        || item.flag_id != 0 || !item.singleton || item.quantity != 1 {
        return Ok(false);
    }
    install_root(db, world, sde, state, item, can.position).await
}

/// Install an already committed durable root into its system actor.
/// The depot adapter proves its parent receipt before entering this common body.
pub(in crate::services::ship) async fn install_root(
    db: &crate::db::Db, world: &Arc<crate::space::World>, sde: &Arc<infinity_sde::Sde>,
    state: SpaceItem, item: Item, position: [f64; 3],
) -> Result<bool, CallError> {
    let Some(root) = infinity_storage::dao::items::loot_rights::root(db, state.item_id).await.map_err(db_err)? else { return Ok(false) };
    if root.type_id != item.type_id || root.owner_id != item.owner_id || root.location_id != item.location_id { return Ok(false); }
    let empty = root.empty;
    // The confirmed law inputs are resolved before the actor turn: a failure
    // here publishes nothing, never a ball whose authority is absent.
    let fit = crate::services::fit::Fit::for_space_type(sde.clone(), item.type_id, Vec::new());
    let seed = crate::services::combat::prepare_condition_with_fit(db, state.item_id, &fit.dogma).await?;
    let fractions = seed.fractions();
    let cold = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let law = crate::services::ship::balls::law_inputs(world, item.owner_id, item.type_id, &cold).await?;
    let (corp, alliance) = crate::services::crimewatch::law::ball_affiliation(&law.owner);
    let lifecycle = Lifecycle {
        phase: if state.anchor_delay_ms > 0 { super::PHASE_UNANCHORED } else { super::PHASE_ACTIVE }, phase_started_at: state.phase_started_at, phase_ready_at: state.phase_ready_at,
        expires_at: state.expires_at, last_interaction_at: state.last_interaction_at, revision: state.revision,
    };
    let condition = seed.into_condition();
    let (item_id, deployment_id, type_id, owner_id, position, decay_seconds, epoch) =
        (state.item_id, state.deployment_id, item.type_id, item.owner_id, position, state.decay_seconds, state.terminal_epoch);
    let (namespace, version) = (state.policy_namespace.clone(), state.policy_version.clone());
    let anchor_delay_ms = state.anchor_delay_ms;
    let sde = sde.clone();
    let admitted = world.with(item.location_id, move |system| -> bool {
        if lifecycle.expires_at <= infinity_core::time::filetime_now() { return false; }
        // An already-published can proves its exact identity: the same
        // deployment, a live ball, a combat record and its bound law.
        if let Some(deployment) = system.deployable(item_id) {
            let Some(ball) = system.ball(item_id) else { return false };
            let Some(membership) = system.combat_membership_generation(item_id) else { return false };
            return deployment.deployment_id == deployment_id && deployment.epoch == epoch
                && deployment.current.phase == lifecycle.phase
                && deployment.current.expires_at == lifecycle.expires_at
                && !deployment.lifecycle_owned() && ball.owner_id == owner_id && ball.type_id == type_id
                && system.has_current_law(item_id, membership);
        }
        // A foreign occupant of the id is a conflict, never an overwrite.
        if system.contains(item_id) { return false; }
        let Ok(mut ball) = crate::space::System::deployable_ball(item_id, type_id, owner_id, corp, position, &lifecycle, &sde) else { return false; };
        ball.alliance_id = alliance;
        ball.health = fractions;
        system.add_persistent_ship(ball);
        system.admit_deployable(item_id, deployment_id, epoch, lifecycle, lifecycle, 0.0, anchor_delay_ms, decay_seconds, namespace, version, None);
        system.install_condition(item_id, condition, fit);
        let Some(membership) = system.combat_membership_generation(item_id) else { return false; };
        if !system.bind_cold_law(item_id, membership, law) { return false; }
        system.publish_is_empty(item_id, empty);
        true
    }).await;
    drop(cold);
    Ok(admitted.unwrap_or(false))
}

/// The can lifetime one retained depot policy publishes, in seconds.
/// A depot kind without the authored depot rules cannot plan a can at all.
pub(super) fn can_lifetime_seconds(namespace: &str, version: &str) -> Result<i64, CallError> {
    let pin = crate::lua::retained_content(namespace, version)
        .map_err(|_| CallError::Internal(anyhow::anyhow!("depot retained policy is absent")))?;
    Ok(pin.fields_deployables().and_then(|definitions| definitions.depot())
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("depot retained policy is absent")))?.can_lifetime_seconds)
}

/// The frozen can plan a depot terminal needs, or `None` when no child
/// survives into it. The plan carries the lifetime; the executing transaction
/// stamps birth and expiry from its own clock.
pub(super) fn plan_can(
    lines: &[TerminalCargoLine], namespace: &str, version: &str, owner: i64, position: [f64; 3], deployment_id: i64,
) -> Result<Option<TerminalCanPlan>, CallError> {
    if !lines.iter().any(|line| line.to_can) { return Ok(None); }
    let lifetime_seconds = can_lifetime_seconds(namespace, version)?;
    if lifetime_seconds <= 0 { return Err(CallError::Internal(anyhow::anyhow!("depot can lifetime is not positive"))); }
    Ok(Some(TerminalCanPlan {
        type_id: i64::from(TYPE_EJECTED_CAN), owner_id: owner, position, deployment_id, lifetime_seconds,
    }))
}

/// Apply the frozen subtree plan inside the same commit: spawn the can when
/// the plan names one and land every `to_can` child under flag 0, publishing
/// the can and each moved child to its owner like an ordinary transfer.
/// Returns the root plus every destroyed child for the guarded delete; a
/// Scoop applies the same plan and moves the root instead.
pub(super) async fn apply_cargo(
    tx: &Transaction<'_>, sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox, fact: &TerminalFact, children: &[infinity_storage::dao::items::loading::Item],
) -> Result<Vec<i64>, CallError> {
    let mut dead = vec![fact.item_id];
    let can_id = match &fact.can {
        Some(can) => {
            let item_id = spawn_can(tx, can, fact.source_location_id, &fact.policy_namespace, &fact.policy_version).await?;
            if let Some(spawned) = load_items(tx, sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next() {
                outbox.notify_pilot(can.owner_id, "OnItemChange", vec![infinity_service::items::item_row(&spawned), marshal::Value::Dict(vec![]), marshal::Value::None]);
            }
            Some(item_id)
        }
        None => None,
    };
    for line in &fact.cargo {
        if line.to_can {
            // Only the top-level child is re-parented: its subtree rides the
            // intact container; deeper lines never change parent directly.
            if line.location_id != fact.item_id { continue; }
            let can_id = can_id.ok_or_else(unknown)?;
            let child = children.iter().find(|item| item.item_id == line.item_id).ok_or_else(unknown)?;
            let from = child.location_id;
            let from_flag = child.flag_id;
            move_to_can(tx, can_id, child).await?;
            if let Some(moved) = load_items(tx, sde, ItemQuery::Id(line.item_id)).await.map_err(db_err)?.into_iter().next() {
                infinity_service::items::notify_owner_item_change(outbox, &moved, moved.owner_id,
                    [(infinity_core::consts::IX_LOCATION_ID, marshal::Value::Int(from)), (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(from_flag)))]);
            }
        } else {
            dead.push(line.item_id);
        }
    }
    Ok(dead)
}
