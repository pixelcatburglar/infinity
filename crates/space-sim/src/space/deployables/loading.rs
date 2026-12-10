//! Cold preparation and publication of persistent deployables.
//! Canonical item and lifecycle rows are recovered before the initial scene;
//! unresolved transitions and expired deployments require their own lifecycle owner.
//! A passed reinforcement deadline re-anchors the loaded shield at that
//! deadline, so the survivor charges by real elapsed time rather than again.
use super::{DepotProfile, Lifecycle, System};
use crate::services::{combat::groups_health::Condition, fit::Fit, inventory::reachability::ColdScope}; use infinity_service::call::CallError;
use crate::space::{self, Ball};
use crate::space::combat::law::LawInputs;
use crate::services::ship::deployables::{KIND_DEPOT, KIND_DISRUPTOR, PHASE_ACTIVE, PHASE_DEPLOYING, PHASE_REINFORCED};
use infinity_core::consts::dogma::ATTR_RADIUS;

pub(crate) struct PreparedDeployable {
    ball: Ball,
    condition: Condition,
    fit: Fit,
    deployment: i64,
    epoch: i64,
    saved: Lifecycle,
    current: Lifecycle,
    radius: f64,
    anchor_delay_ms: i64,
    decay_seconds: i64,
    kind: PreparedKind,
    empty: bool,
    policy_namespace: String,
    policy_version: String,
    law: Option<LawInputs>,
}

impl PreparedDeployable {
    /// Bind the confirmed law inputs for this exact prepared ball under the
    /// caller's existing cold read fence. The affiliation is the same law
    /// owner, never a default.
    pub(crate) async fn bind_law(
        &mut self, world: &crate::space::World, cold: &crate::services::crimewatch::law::LawCold,
    ) -> Result<(), CallError> {
        let inputs = crate::services::ship::balls::law_inputs(world, self.ball.owner_id, self.ball.type_id, cold).await?;
        let (corp, alliance) = crate::services::crimewatch::law::ball_affiliation(&inputs.owner);
        self.ball.corp_id = corp;
        self.ball.alliance_id = alliance;
        self.law = Some(inputs);
        Ok(())
    }
}

fn failure(error: CallError) -> anyhow::Error {
    match error {
        CallError::Internal(error) => error,
        CallError::User { msg, .. } => anyhow::anyhow!(msg),
    }
}

/// Validated canonical kind, durable phase and typed depot profile of one row.
#[derive(Clone, Copy)]
enum PreparedKind {
    Disruptor,
    Depot(DepotProfile),
    Tractor,
    Cyno,
    Remaining,
    /// The ejected-cargo can: an ordinary container, never depot behaviour.
    Can,
    Secure,
}

/// The durable phases each kind may still hold; stable phases must already be
/// past their readiness, transitional ones keep their deadline owner.
fn kind_of(state: &infinity_storage::dao::items::space_items::SpaceItem, item_type: i32, sde: &infinity_sde::Sde, now: i64) -> Option<(PreparedKind, &'static str)> {
    let stable_past = state.phase_ready_at <= now;
    match state.kind.as_str() {
        KIND_DISRUPTOR => {
            if state.field_radius_m <= 0.0 || !state.field_radius_m.is_finite() || state.anchor_delay_ms <= 0
                || sde.space_components.decay(item_type).is_none() { return None; }
            let phase = match state.phase.as_str() {
                "unanchored" if stable_past => crate::services::ship::deployables::PHASE_UNANCHORED,
                "anchored" if stable_past => crate::services::ship::deployables::PHASE_ANCHORED,
                "anchoring" => crate::services::ship::deployables::PHASE_ANCHORING,
                "unanchoring" => crate::services::ship::deployables::PHASE_UNANCHORING,
                _ => return None,
            };
            Some((PreparedKind::Disruptor, phase))
        }
        KIND_DEPOT => {
            if state.field_radius_m != 0.0 || state.anchor_delay_ms != 0 { return None; }
            let definition = sde.space_components.depot(item_type)?;
            let phase = match state.phase.as_str() {
                PHASE_ACTIVE if stable_past => PHASE_ACTIVE,
                PHASE_DEPLOYING => PHASE_DEPLOYING,
                PHASE_REINFORCED => PHASE_REINFORCED,
                _ => return None,
            };
            Some((PreparedKind::Depot(DepotProfile::of(definition)), phase))
        }
        crate::services::ship::deployables::KIND_TRACTOR => {
            if state.field_radius_m != 0.0 || state.anchor_delay_ms != 0 || sde.space_components.tractor(item_type).is_none() { return None; }
            let phase = match state.phase.as_str() {
                PHASE_ACTIVE if stable_past => PHASE_ACTIVE,
                PHASE_DEPLOYING => PHASE_DEPLOYING,
                _ => return None,
            };
            Some((PreparedKind::Tractor, phase))
        }
        crate::services::ship::deployables::KIND_CYNO => {
            if state.field_radius_m != 0.0 || state.anchor_delay_ms != 0 || sde.space_components.cyno(item_type).is_none() { return None; }
            let phase = match state.phase.as_str() {
                PHASE_ACTIVE if stable_past => PHASE_ACTIVE,
                PHASE_DEPLOYING => PHASE_DEPLOYING,
                _ => return None,
            };
            Some((PreparedKind::Cyno, phase))
        }
        kind if crate::services::ship::deployables::remaining_kind(kind) => {
            let definition = sde.space_components.remaining(item_type)?;
            if state.field_radius_m != 0.0 || state.anchor_delay_ms != 0
                || kind != crate::services::ship::deployables::remaining::kind(definition) { return None; }
            let phase = match state.phase.as_str() {
                PHASE_ACTIVE if stable_past => PHASE_ACTIVE,
                PHASE_DEPLOYING => PHASE_DEPLOYING,
                _ => return None,
            };
            Some((PreparedKind::Remaining, phase))
        }
        crate::services::ship::space_items::KIND_PHYSICAL if crate::services::inventory::secure::secure_type(sde, item_type) => {
            if state.field_radius_m != 0.0 || state.anchor_delay_ms != crate::services::inventory::secure::anchor_delay(sde, item_type).ok()? { return None; }
            let phase = match state.phase.as_str() {
                "unanchored" if stable_past => crate::services::ship::deployables::PHASE_UNANCHORED,
                "anchored" if stable_past => crate::services::ship::deployables::PHASE_ANCHORED,
                "anchoring" => crate::services::ship::deployables::PHASE_ANCHORING,
                "unanchoring" => crate::services::ship::deployables::PHASE_UNANCHORING,
                _ => return None,
            };
            Some((PreparedKind::Secure, phase))
        }
        kind if crate::services::ship::space_items::container_kind(kind) => {
            let valid_type = if kind == crate::services::ship::space_items::KIND_PHYSICAL {
                crate::services::ship::space_items::physical_type(sde, item_type)
            } else { item_type == infinity_core::consts::TYPE_CARGO_CONTAINER };
            if state.field_radius_m != 0.0 || state.anchor_delay_ms != 0 || !valid_type { return None; }
            if state.phase.as_str() == PHASE_ACTIVE && stable_past {
                Some((PreparedKind::Can, PHASE_ACTIVE))
            } else {
                None
            }
        }
        _ => None,
    }
}
impl System {
    pub(crate) async fn prepare_cold_deployables(scope: &ColdScope<'_>) -> anyhow::Result<Vec<PreparedDeployable>> {
        let world = scope.world();
        let db = world.db();
        let sde = world.sde();
        crate::services::ship::deployables::jobs::recover_cold(db, world, scope).await.map_err(failure)?;
        let states = infinity_storage::dao::items::space_items::in_system(db, scope.system()).await?;
        if states.is_empty() { return Ok(Vec::new()); }
        let positioned = infinity_storage::dao::items::space_ships::unpiloted(db, scope.system()).await?;
        let mut prepared = Vec::with_capacity(states.len());
        for state in states {
            let invalid = || anyhow::anyhow!("invalid cold deployable {}", state.item_id);
            let now = infinity_core::time::filetime_now();
            if state.item_id <= 0 || state.deployment_id <= 0
                || state.revision < 0 || state.terminal_epoch < 0 || state.pending_terminal.is_some()
                || state.deployed_at <= 0 || state.phase_started_at < state.deployed_at
                || state.phase_ready_at < state.phase_started_at || state.last_interaction_at < state.deployed_at
                || state.anchor_delay_ms < 0 || state.decay_seconds <= 0 || state.policy_namespace.is_empty() || state.policy_version.is_empty()
                || state.expires_at <= 0 {
                return Err(invalid());
            }
            // A due root is deleted by the shared terminal, never published as a ball.
            if state.expires_at <= now { continue; }
            let saved = Lifecycle {
                phase: "", phase_started_at: state.phase_started_at, phase_ready_at: state.phase_ready_at,
                expires_at: state.expires_at, last_interaction_at: state.last_interaction_at, revision: state.revision,
            };
            let policy = crate::lua::retained_content(&state.policy_namespace, &state.policy_version).map_err(failure)?;
            if policy.fields_deployables().is_none_or(|definition| !definition.lifecycle()
                || (state.kind.as_str() == KIND_DEPOT && definition.depot().is_none())
                || (matches!(state.kind.as_str(), crate::services::ship::space_items::KIND_JETCAN | crate::services::ship::space_items::KIND_PHYSICAL)
                    && definition.ordinary().is_none())) { return Err(invalid()); }
            let item = infinity_service::items::load_items(db, sde, infinity_storage::dao::items::loading::ItemQuery::Id(state.item_id))
                .await.map_err(|error| anyhow::anyhow!("{error:?}"))?.into_iter().next().ok_or_else(invalid)?;
            let Some((kind, durable_phase)) = kind_of(&state, item.type_id, sde, now) else { return Err(invalid()) };
            if state.kind.as_str() == crate::services::ship::deployables::KIND_TRACTOR
                && policy.fields_deployables().and_then(|definition| definition.tractor(item.type_id)).is_none() { return Err(invalid()); }
            if state.kind.as_str() == crate::services::ship::deployables::KIND_CYNO
                && policy.fields_deployables().is_none_or(|definition| !definition.cyno(item.type_id)) { return Err(invalid()); }
            if item.location_id != scope.system() || item.flag_id != 0 || item.owner_id <= 0
                || !item.singleton || item.quantity != 1 { return Err(invalid()); }
            // Depot roots and cans may hold their cargo subtree cold; a
            // disruptor stays a leaf. Clone-marked or lifecycle-owning
            // children refuse the whole cold set either way.
            let subtree = infinity_storage::dao::items::inventory::descendants(db, &[item.item_id]).await?;
            let child_ids: Vec<i64> = subtree.iter().copied().filter(|id| *id != item.item_id).collect();
            let subtree_ok = match state.kind.as_str() {
                KIND_DISRUPTOR | crate::services::ship::deployables::KIND_CYNO => child_ids.is_empty(),
                kind if crate::services::ship::deployables::remaining_kind(kind) => child_ids.is_empty(),
                kind if kind == KIND_DEPOT || kind == crate::services::ship::deployables::KIND_TRACTOR || crate::services::ship::space_items::container_kind(kind) => true,
                _ => false,
            };
            if !subtree_ok || infinity_storage::dao::items::inventory::has_clone_child(db, &subtree).await?
                || (!child_ids.is_empty() && infinity_storage::dao::items::space_items::any_state(db, &child_ids).await?) { return Err(invalid()); }
            let position = positioned.iter().find(|row| row.item_id == item.item_id && row.type_id == item.type_id && row.owner_id == item.owner_id).ok_or_else(invalid)?;
            let versions = infinity_storage::dao::items::positions::versions(db, &[item.item_id], scope.system()).await?;
            if versions.get(&item.item_id).is_none_or(|version| version.is_empty()) { return Err(invalid()); }
            let saved = Lifecycle { phase: durable_phase, ..saved };
            // The same pure fold the live readiness worker uses: a due
            // transitional phase becomes its stable projection, while a future
            // one keeps its transitional projection and remains deadline-owned.
            let current = super::fold_ready(saved, now).unwrap_or(saved);
            let fit = Fit::for_space_type(sde.clone(), item.type_id, Vec::new());
            let seed = crate::services::combat::prepare_condition_with_fit(db, item.item_id, &fit.dogma).await.map_err(failure)?;
            let mut ball = Self::deployable_ball(item.item_id, item.type_id, item.owner_id, position.corporation_id, position.pos, &current, sde).map_err(failure)?;
            ball.health = seed.fractions();
            let mut condition = seed.into_condition();
            if saved.phase == PHASE_REINFORCED && current.phase == PHASE_ACTIVE {
                // The deadline passed while the system was cold: the shield was
                // zeroed at that deadline and recharges by real elapsed time.
                condition.now[0] = 0.0;
                condition.shield_at = saved.phase_ready_at;
            }
            prepared.push(PreparedDeployable { ball, condition, fit, deployment: state.deployment_id,
                epoch: state.terminal_epoch, saved, current, radius: state.field_radius_m,
                anchor_delay_ms: state.anchor_delay_ms, decay_seconds: state.decay_seconds, kind, empty: child_ids.is_empty(),
                policy_namespace: state.policy_namespace, policy_version: state.policy_version, law: None });
        }
        Ok(prepared)
    }

    pub(crate) fn install_cold_deployables(&mut self, prepared: Vec<PreparedDeployable>) -> anyhow::Result<()> {
        let mut ids = std::collections::HashSet::new();
        let mut deployments = std::collections::HashSet::new();
        for row in &prepared {
            let profile_ok = match row.kind {
                PreparedKind::Cyno | PreparedKind::Remaining => row.radius == 0.0 && row.anchor_delay_ms == 0
                    && matches!(row.saved.phase, PHASE_DEPLOYING | PHASE_ACTIVE)
                    && matches!(row.current.phase, PHASE_DEPLOYING | PHASE_ACTIVE),
                PreparedKind::Tractor => row.radius == 0.0 && row.anchor_delay_ms == 0
                    && matches!(row.saved.phase, PHASE_DEPLOYING | PHASE_ACTIVE)
                    && matches!(row.current.phase, PHASE_DEPLOYING | PHASE_ACTIVE),
                PreparedKind::Depot(_) => row.radius == 0.0 && row.anchor_delay_ms == 0
                    && matches!(row.saved.phase, PHASE_DEPLOYING | PHASE_ACTIVE | PHASE_REINFORCED)
                    && matches!(row.current.phase, PHASE_DEPLOYING | PHASE_ACTIVE | PHASE_REINFORCED),
                PreparedKind::Can => row.radius == 0.0 && row.anchor_delay_ms == 0
                    && row.saved.phase == PHASE_ACTIVE && row.current.phase == PHASE_ACTIVE,
                PreparedKind::Secure => row.radius == 0.0 && row.anchor_delay_ms > 0
                    && matches!(row.saved.phase, "anchored" | "unanchored" | "anchoring" | "unanchoring")
                    && matches!(row.current.phase, "anchored" | "unanchored" | "anchoring" | "unanchoring"),
                PreparedKind::Disruptor => row.radius.is_finite() && row.radius > 0.0 && row.anchor_delay_ms > 0
                    && matches!(row.saved.phase, "anchored" | "unanchored" | "anchoring" | "unanchoring")
                    && matches!(row.current.phase, "anchored" | "unanchored" | "anchoring" | "unanchoring"),
            };
            if self.contains(row.ball.id) || !ids.insert(row.ball.id) || !deployments.insert(row.deployment)
                || row.deployment <= 0 || row.saved.revision < 0 || row.epoch < 0
                || !profile_ok
                || row.decay_seconds <= 0
                || row.policy_namespace.is_empty() || row.policy_version.is_empty() || row.law.is_none() {
                anyhow::bail!("conflicting cold deployable {}", row.ball.id);
            }
        }
        for row in prepared {
            let id = row.ball.id;
            let field_active = row.current.phase == "anchored" && row.radius > 0.0;
            self.add_persistent_ship(row.ball);
            let generation = self.admit_deployable(
                id, row.deployment, row.epoch, row.saved, row.current, row.radius,
                row.anchor_delay_ms, row.decay_seconds, row.policy_namespace, row.policy_version,
                match row.kind { PreparedKind::Depot(profile) => Some(profile), _ => None },
            );
            self.install_condition(id, row.condition, row.fit);
            let Some(law) = row.law else {
                anyhow::bail!("cold deployable law missing for {id}");
            };
            let Some(membership) = self.combat_membership_generation(id) else {
                anyhow::bail!("cold deployable law membership missing for {id}");
            };
            if !self.bind_cold_law(id, membership, law) {
                anyhow::bail!("cold deployable law refused for {id}");
            }
            if matches!(row.kind, PreparedKind::Tractor) { self.install_automatic_tractor(id).map_err(failure)?; }
            if matches!(row.kind, PreparedKind::Cyno) && !self.install_cyno_beacon(id, None) {
                anyhow::bail!("cold mobile beacon profile missing for {id}");
            }
            if matches!(row.kind, PreparedKind::Remaining) && !self.install_remaining_deployable(id) {
                anyhow::bail!("cold remaining deployable profile missing for {id}");
            }
            if matches!(row.kind, PreparedKind::Can | PreparedKind::Secure) { self.publish_is_empty(id, row.empty); }
            if field_active && !self.begin_interdiction(id, id, generation, row.radius) {
                anyhow::bail!("cold deployable field refused for {id}");
            }
        }
        Ok(())
    }

    /// The ball one deployable root publishes, including the depot component
    /// slim fields the client registry reads for that kind.
    pub(crate) fn deployable_ball(id: i64, type_id: i32, owner: i64, corp: i64, pos: infinity_core::vector::V3, lifecycle: &Lifecycle, sde: &infinity_sde::Sde) -> Result<Ball, CallError> {
        let radius = sde.types.get(type_id).and_then(|ty| ty.attribute(ATTR_RADIUS).or(ty.radius)).filter(|radius| radius.is_finite() && *radius > 0.0)
            .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION))? as f32;
        let mut ball = Ball {
            id, type_id, owner_id: owner, corp_id: corp, alliance_id: -1, char_id: None,
            mode: space::MODE_STOP, radius, signature_radius: Some(f64::from(radius)), mass: 0.0,
            max_vel: 0.0, agility: 0.0, speed_fraction: 0.0, pos, vel: [0.0; 3],
            old_pos: pos, old_vel: [0.0; 3], segment_acceleration: None, goto: [0.0; 3],
            follow_id: 0, follow_range: 0.0, free: true, global: false, massive: false, interactive: true,
            warp: space::WarpState::default(), last_ms: infinity_core::time::now_ms(), interpolation_anchor_ms: 0,
            effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0, 1.0, 1.0], launcher: 0, slim: Vec::new(),
        };
        if crate::services::inventory::secure::secure_type(sde, type_id) {
            ball.free = lifecycle.phase == crate::services::ship::deployables::PHASE_UNANCHORED;
        }
        if let Some(definition) = sde.space_components.depot(type_id) {
            ball.slim = super::reinforcement::component_fields(&DepotProfile::of(definition), lifecycle);
        }
        if let Some(definition) = sde.space_components.tractor(type_id) {
            ball.slim = super::reinforcement::component_fields(&DepotProfile::of(&definition.deploy), lifecycle)
                .into_iter().filter(|(key, _)| *key != "component_reinforce").collect();
        }
        if let Some(definition) = sde.space_components.cyno(type_id) {
            ball.free = false;
            ball.slim = super::cyno::component_fields(definition.activate_seconds, lifecycle);
        }
        if let Some(definition) = sde.space_components.remaining(type_id) {
            ball.free = false;
            ball.global = definition.always_global;
            ball.slim = super::cyno::component_fields(definition.deploy.activate_seconds, lifecycle);
            if matches!(definition.behaviour, infinity_sde::space_components::remaining::Behaviour::MicroJump { .. }) {
                ball.slim.push(("component_microJumpDriver", marshal::Value::None));
            }
        }
        Ok(ball)
    }
}
