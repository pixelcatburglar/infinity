//! Native Drop of a published mobile deployable from a ship's cargo.
//! `eveMisc.LaunchFromShip` supplies the source id and quantity. Hub sources
//! stay on the sovereignty kernel; classic disruptors anchor manually while
//! component-driven roots activate on the existing phase deadline. SDE defines
//! placement, security, count and environmental restrictions; runtime state
//! remains in the existing actor and `game.space_item_state`.
use infinity_core::consts::{CATEGORY_SHIP, FILETIME_SECOND, FLAG_CARGO, FLAG_MOBILE_DEPOT_HOLD};
use {infinity_storage::dao::{characters::ship, items::{inventory, loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, space_items::{self, SpaceItem}}}, crate::{db::outbox::{dispatch_world, Outbox}, services::{inventory::stacks::split_stack}, space}}; use infinity_service::call::{db_err, notify_error, CallError}; use infinity_service::identity::Identity; use infinity_service::items::load_items;
use infinity_core::time::filetime_now;
use marshal::Value;
use std::sync::Arc;

pub(crate) struct Dropped { pub item_id: i64 }

fn refused() -> CallError { notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }
/// Serialize component placement through post-commit scene admission, so two
/// concurrent drops cannot both pass the same spacing check. This is not an
/// economy gate and no cycle, inventory take or terminal acquires it.
fn placement_gate() -> &'static tokio::sync::Mutex<()> {
    static GATE: std::sync::LazyLock<tokio::sync::Mutex<()>> = std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));
    &GATE
}

/// Startup-validated ordinary mobile deployables admitted by this cargo path.
pub(crate) fn supported(sde: &infinity_sde::Sde, type_id: i32) -> bool {
    sde.space_components.decay(type_id).is_some() || sde.space_components.cargo_capacity(type_id).is_some()
        || sde.space_components.cyno(type_id).is_some() || sde.space_components.remaining(type_id).is_some()
}

pub(crate) async fn drop_one(db: &crate::db::Db, world: &Arc<space::World>, sde: &Arc<infinity_sde::Sde>, identity: &Identity, source_id: i64, quantity: i32, behalf: Option<i64>) -> Result<Dropped, CallError> {
    let character = identity.char_id;
    if character <= 0 || source_id <= 0 || quantity != 1 || behalf.is_some_and(|id| id != character) { return Err(refused()); }
    let current = ship::current(db, character).await.map_err(db_err)?.ok_or_else(refused)?;
    let system_id = current.system.ok_or_else(refused)?;
    let ship_id = current.ship.ok_or_else(refused)?;
    if current.station.is_some() || identity.ship_id != Some(ship_id) || identity.system_id != Some(system_id) || identity.corp_id != current.corporation { return Err(refused()); }
    let pin = crate::lua::content_policy(crate::lua::content::fields_deployables::NAMESPACE)?;
    let _admission = crate::lua::admit_content(&pin)?;
    if pin.fields_deployables().is_none_or(|definitions| !definitions.lifecycle()) { return Err(refused()); }
    let policy_version = pin.version().to_owned();
    let policy_namespace = pin.namespace().to_owned();
    let engaged = crate::services::combat::loaded::LoadedHolds::arm(world, &[(system_id, ship_id)], refused()).await?;
    let source_type = load_items(db, &sde, ItemQuery::Id(source_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?.type_id;
    let tractor = sde.space_components.tractor(source_type);
    let depot = sde.space_components.depot(source_type).cloned().or_else(|| tractor.map(|row| row.deploy.clone()));
    let is_tractor = tractor.is_some();
    let cyno = sde.space_components.cyno(source_type);
    let remaining = sde.space_components.remaining(source_type);
    let is_remaining = remaining.is_some();
    let _placement = if depot.is_some() || cyno.is_some() || remaining.is_some() { Some(placement_gate().lock().await) } else { None };
    let (fleet, cyno_position) = if let Some(definition) = cyno {
        if pin.fields_deployables().is_none_or(|definitions| !definitions.cyno(source_type)) { return Err(refused()); }
        let (fleet, position) = super::cyno::admit(db, world, sde, identity, source_type, definition).await?;
        (fleet, Some(position))
    } else { (None, None) };
    let position = if let Some(definition) = remaining {
        super::remaining::admit(db, world, sde, identity, source_type, definition).await?
    } else if let Some(position) = cyno_position { position } else { match &depot {
        Some(definition) => {
            if pin.fields_deployables().is_none_or(|definitions| if is_tractor { definitions.tractor(source_type).is_none() } else { definitions.depot().is_none() }) { return Err(refused()); }
            let group = sde.types.get(source_type).and_then(|ty| ty.group_id).ok_or_else(refused)?;
            let radius = sde.types.get(source_type).and_then(|ty| ty.fit_attribute(infinity_core::consts::dogma::ATTR_RADIUS))
                .filter(|radius| radius.is_finite() && *radius >= 0.0).ok_or_else(refused)?;
            let definition = definition.clone();
            world.with(system_id, move |system| system.depot_drop_position(ship_id, group, &definition, radius)).await.flatten().ok_or_else(refused)?
        }
        None => world.with(system_id, move |system| {
            let ball = system.ball(ship_id)?;
            if ball.mode == space::MODE_WARP || ball.cloak != 0 { return None; }
            system.sample_position(ship_id)
        }).await.flatten().ok_or_else(refused)?,
    }};
    let ship_guard = world.lock_ship(ship_id).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(world, engaged, refused()).await?;
    holds.may_execute();
    let rows = holds.settlement();
    let world = world.clone();
    db.transaction(|tx, outbox: &mut Outbox| {
        let (sde, rows, policy_namespace, policy_version, position) = (sde.clone(), rows.clone(), policy_namespace.clone(), policy_version.clone(), position);
        Box::pin(async move {
            let actual = ship::current(tx, character).await.map_err(db_err)?.ok_or_else(refused)?;
            if actual.station.is_some() || actual.system != Some(system_id) || actual.ship != Some(ship_id) || actual.corporation != current.corporation { return Err(refused()); }
            if behalf.is_some() && behalf != Some(character) { return Err(refused()); }
            let candidates = inventory::descendants_and_ancestors(tx, &[source_id], &[ship_id]).await.map_err(db_err)?;
            if candidates.len() != 2 { return Err(refused()); }
            let requests = vec![
                LockRequest { item_id: ship_id, strength: LockStrength::Update },
                LockRequest { item_id: source_id, strength: LockStrength::Update },
            ];
            let _locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await?;
            rows.settle_in(tx, outbox).await?;
            rows.refresh_cargo_on_commit(outbox);
            let hull = load_items(tx, &sde, ItemQuery::Id(ship_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if hull.owner_id != character || hull.location_id != system_id || hull.category_id != i64::from(CATEGORY_SHIP) || !hull.singleton { return Err(refused()); }
            let source = load_items(tx, &sde, ItemQuery::Id(source_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            let tractor = sde.space_components.tractor(source.type_id);
            let depot = sde.space_components.depot(source.type_id).cloned().or_else(|| tractor.map(|row| row.deploy.clone()));
            let cyno = sde.space_components.cyno(source.type_id);
            let remaining = sde.space_components.remaining(source.type_id);
            if source.type_id != source_type || !supported(&sde, source.type_id) { return Err(refused()); }
            let allowed_flag = if depot.is_some() { matches!(source.flag_id, FLAG_CARGO | FLAG_MOBILE_DEPOT_HOLD) } else { source.flag_id == FLAG_CARGO };
            if source.owner_id != character || source.location_id != ship_id || !allowed_flag || source.quantity < 1 { return Err(refused()); }
            let now = filetime_now();
            let (kind, phase, phase_ready_at, field_radius_m, anchor_delay_ms, decay_seconds) = if let Some(definition) = cyno {
                let ready = now.checked_add(definition.activate_seconds.checked_mul(FILETIME_SECOND).ok_or_else(|| CallError::Internal(anyhow::anyhow!("activate overflow")))?).ok_or_else(|| CallError::Internal(anyhow::anyhow!("activate overflow")))?;
                (super::KIND_CYNO, super::PHASE_DEPLOYING, ready, 0.0, 0, definition.decay_seconds)
            } else if let Some(definition) = remaining {
                let ready = now + definition.deploy.activate_seconds * FILETIME_SECOND;
                (super::remaining::kind(definition), super::PHASE_DEPLOYING, ready, 0.0, 0, definition.deploy.decay_seconds)
            } else { match &depot {
                Some(definition) => {
                    let map = sde.map.system(system_id).ok_or_else(refused)?;
                    if map.security.is_some_and(|security| !security.is_finite() || security > definition.max_security) { return Err(refused()); }
                    let ready = now.checked_add(definition.activate_seconds.checked_mul(FILETIME_SECOND).ok_or_else(|| CallError::Internal(anyhow::anyhow!("activate overflow")))?).ok_or_else(|| CallError::Internal(anyhow::anyhow!("activate overflow")))?;
                    (if tractor.is_some() { super::KIND_TRACTOR } else { super::KIND_DEPOT }, super::PHASE_DEPLOYING, ready, 0.0, 0, definition.decay_seconds)
                }
                None => {
                    let definition = sde.space_components.decay(source.type_id).ok_or_else(refused)?.clone();
                    if crate::services::crimewatch::empire_system(&sde, system_id) || system_id == infinity_core::consts::ZARZAKH_SYSTEM_ID { return Err(refused()); }
                    (super::KIND_DISRUPTOR, super::PHASE_UNANCHORED, now, definition.field_radius_m, definition.anchor_delay_ms, definition.decay_seconds)
                }
            }};
            let item_id = if source.quantity > 1 {
                split_stack(tx, &sde, Some(&_locks), &source, 1, character, ship_id, source.flag_id, true).await?
            } else { source.item_id };
            let item = load_items(tx, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if !infinity_storage::dao::items::sovereignty::place(tx, &item, system_id, character, position).await.map_err(db_err)? { return Err(refused()); }
            let expires = now.checked_add(decay_seconds.checked_mul(FILETIME_SECOND).ok_or_else(|| CallError::Internal(anyhow::anyhow!("decay overflow")))?).ok_or_else(|| CallError::Internal(anyhow::anyhow!("decay overflow")))?;
            let deployment_id = space_items::next_deployment_id(tx).await.map_err(db_err)?;
            let row = SpaceItem {
                item_id, deployment_id, kind: kind.into(), phase: phase.into(),
                deployed_at: now, phase_started_at: now, phase_ready_at, expires_at: expires, last_interaction_at: now,
                revision: 0, terminal_epoch: 0, policy_namespace, policy_version, pending_terminal: None,
                field_radius_m, anchor_delay_ms, decay_seconds,
            };
            if !space_items::insert(tx, &row).await.map_err(db_err)? { return Err(refused()); }
            if depot.is_some() || cyno.is_some() || remaining.is_some() {
                let activation = infinity_storage::jobs::Job {
                    id: super::jobs::lifecycle_id(deployment_id, 0),
                    kind: super::jobs::LIFECYCLE_KIND.into(),
                    due_at: phase_ready_at,
                    payload: serde_json::to_string(&super::jobs::LifecycleJob {
                        item_id, deployment_id, operation: 0, epoch: 0, location_id: system_id,
                    }).map_err(|error| CallError::Internal(error.into()))?,
                };
                if infinity_storage::dao::jobs::ensure_once(tx, &activation, now).await.map_err(db_err)? != 1 { return Err(refused()); }
            }
            let expiry = infinity_storage::jobs::Job {
                id: super::jobs::expiry_id(deployment_id, expires),
                kind: super::jobs::LIFECYCLE_KIND.into(),
                due_at: expires,
                payload: serde_json::to_string(&super::jobs::LifecycleJob {
                    item_id, deployment_id, operation: 0, epoch: 0, location_id: system_id,
                }).map_err(|error| CallError::Internal(error.into()))?,
            };
            if infinity_storage::dao::jobs::ensure_once(tx, &expiry, now).await.map_err(db_err)? != 1 { return Err(refused()); }
            let placed = load_items(tx, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            outbox.notify_pilot(character, "OnItemChange", vec![infinity_service::items::item_row(&placed), Value::Dict(vec![]), Value::None]);
            let fit = crate::services::fit::Fit::for_space_type(sde.clone(), source.type_id, Vec::new());
            let seed = crate::services::combat::prepare_condition_with_fit(tx, item_id, &fit.dogma).await?;
            let fractions = seed.fractions();
            let lifecycle = crate::space::system::Lifecycle {
                phase, phase_started_at: now, phase_ready_at,
                expires_at: expires, last_interaction_at: now, revision: 0,
            };
            Ok((item_id, source.type_id, field_radius_m, deployment_id, row.terminal_epoch,
                anchor_delay_ms, decay_seconds, row.policy_namespace.clone(), row.policy_version.clone(),
                lifecycle, seed.into_condition(), fit, fractions, position, depot))
        })
    }, |placed, outbox| {
        let world = world.clone();
        async move {
            let _ship_guard = ship_guard;
            if remaining.is_some_and(|definition| definition.suspect_when_deployed) {
                let until = crate::services::crimewatch::loot::suspect_deadline(filetime_now());
                crate::services::crimewatch::flag_suspect(&world, character, until).await;
            }
            let (published, type_id, radius, deployment_id, epoch, anchor_delay_ms, decay_seconds, namespace, version, lifecycle, condition, fit, fractions, position, depot) = placed;
            let mut ball = space::System::deployable_ball(published, type_id, character, current.corporation, position, &lifecycle, &sde)?;
            ball.health = fractions;
            let (owner_id, ball_type) = (ball.owner_id, ball.type_id);
            let cold = crate::services::crimewatch::law::LawCold::acquire(&world).await;
            let law = crate::services::ship::balls::law_inputs(&world, owner_id, ball_type, &cold).await;
            let (ball, law) = match law {
                Ok(inputs) => {
                    let (corp, alliance) = crate::services::crimewatch::law::ball_affiliation(&inputs.owner);
                    ball.corp_id = corp;
                    ball.alliance_id = alliance;
                    (ball, Ok(inputs))
                }
                Err(error) => (ball, Err(error)),
            };
            let actor = world.with(system_id, move |system| -> Result<(), CallError> {
                if system.contains(published) { return law.map(|_| ()); }
                system.add_persistent_ship(ball);
                let profile = if is_tractor { None } else { depot.as_ref().map(space::System::depot_profile) };
                system.admit_deployable(published, deployment_id, epoch, lifecycle, lifecycle, radius, anchor_delay_ms, decay_seconds, namespace, version, profile);
                system.install_condition(published, condition, fit);
                let inputs = law?;
                let Some(membership) = system.combat_membership_generation(published) else {
                    return Err(CallError::Internal(anyhow::anyhow!("deployable law membership missing")));
                };
                if !system.bind_cold_law(published, membership, inputs) {
                    return Err(CallError::Internal(anyhow::anyhow!("deployable law refused")));
                }
                if is_tractor { system.install_automatic_tractor(published)?; }
                if cyno_position.is_some() && !system.install_cyno_beacon(published, fleet) {
                    return Err(CallError::Internal(anyhow::anyhow!("deployable beacon admission missing")));
                }
                if is_remaining && !system.install_remaining_deployable(published) {
                    return Err(CallError::Internal(anyhow::anyhow!("remaining deployable admission missing")));
                }
                Ok(())
            }).await;
            let law_result = actor.unwrap_or_else(|| Err(CallError::Internal(anyhow::anyhow!("deployable actor absent"))));
            drop(cold);
            holds.commit(&world, &[]).await;
            law_result?;
            dispatch_world(Dropped { item_id: published }, outbox, &world)
        }
    }).await
}
