//! Native admission of immutable combat source identities and replay attempts.
//! No client protocol, database, or persistent identity store is involved.
use super::System;
use crate::lua::events::combat::CombatEntity;
use infinity_service::facts::{FactContext, FactOrigin};
use crate::space::combat_facts::{CombatFacts, CombatSource, Refusal};
use crate::npc_security::FrozenMultiplier;
use infinity_dogma::Key;

/// SDE dgmAttributeTypes attributeID 359, `securityStatusKillBonus`.
const ATTR_SECURITY_STATUS_KILL_BONUS: i32 = 359;
fn incarnation(epoch: u64, generation: u64) -> [u8; 16] {
    let mut value = [0; 16];
    value[..8].copy_from_slice(&epoch.to_be_bytes());
    value[8..].copy_from_slice(&generation.to_be_bytes());
    value
}

impl System {
    pub(crate) fn combat_fact_time(&mut self) -> i64 {
        self.nativefact_clock = self.nativefact_clock.max(infinity_core::time::filetime_now());
        self.nativefact_clock
    }
    pub(crate) fn combat_observed_time(&self) -> i64 { self.nativefact_clock }

    /// Reserve one natural asteroid cloud pulse before extraction can remove
    /// the rock. The asteroid, not the miner, remains its immutable source.
    pub(crate) fn prepare_mining_cloud_source(&mut self, rock: i64, type_id: i32)
        -> Result<(CombatSource, u64), Refusal> {
        if self.rock_type(rock) != Some(type_id) || self.ball(rock).is_none() {
            return Err(Refusal::Invalid);
        }
        let weapon_type_id = self.sde().and_then(|sde| sde.types.get(type_id))
            .and_then(|data| data.attribute(infinity_core::consts::dogma::mining::ATTR_DAMAGE_CLOUD_TYPE))
            .filter(|value| value.is_finite() && *value > 0.0 && value.fract() == 0.0 && *value <= f64::from(i32::MAX))
            .map(|value| value as i32).ok_or(Refusal::Invalid)?;
        self.observe_combat_utc()?;
        self.ensure_combat_facts();
        let generation = crate::space::targeting::next_generation();
        let facts = self.combat_facts.as_mut().expect("ledger initialized");
        let identity = incarnation(facts.runtime_epoch(), generation);
        let source = CombatSource {
            actual_actor_character: None,
            entity: CombatEntity { item_id: rock, type_id, incarnation: identity,
                character_id: None, corporation_id: None, alliance_id: None, faction_id: None },
            context: FactContext { corporation_id: None, alliance_id: None, faction_id: None,
                ship_id: None, ship_type_id: None, system_id: Some(self.id), station_id: None,
                origin: FactOrigin::Natural },
            source_is_npc: false, npc_security_multiplier: None,
            controller_incarnation: None, controller_assembly_id: None,
            module_id: None, effect_id: None, weapon_type_id: Some(weapon_type_id),
            activation: identity, sequence: 1,
        };
        facts.register_source(identity, generation, 1)?;
        if let Err(error) = facts.reserve_attempt(&source) {
            let _ = facts.retire_source(identity, generation);
            return Err(error);
        }
        Ok((source, generation))
    }


    pub(crate) fn prepare_body_combat_source(&mut self, source_id: i64, module_id: Option<i64>,
        effect_id: Option<i64>, weapon_type_id: Option<i32>, origin: FactOrigin,
        guard: impl FnOnce(&System) -> bool) -> Result<CombatSource, Refusal> {
        if !self.is_npc(source_id) && self.drone(source_id).is_none() && self.installed_squadron(source_id).is_none() { return Err(Refusal::Invalid); }
        let record = self.actor_combat.get_mut(&source_id).ok_or(Refusal::Invalid)?;
        let sequence = record.source_sequence.checked_add(1).ok_or(Refusal::Overflow)?;
        let generation = *record.body_source_generation.get_or_insert_with(crate::space::targeting::next_generation);
        let source = self.prepare_combat_source(source_id, module_id, effect_id, weapon_type_id,
            origin, generation, sequence, 1, guard)?;
        self.actor_combat.get_mut(&source_id).expect("native source retained in actor turn").source_sequence = sequence;
        Ok(source)
    }

    pub(crate) fn ensure_combat_facts(&mut self) {
        let config = &infinity_config::game().combat;
        let system_id = self.id;
        self.combat_facts.get_or_insert_with(|| CombatFacts::new(crate::handshake::random_u64(), system_id,
            config.progress_key_capacity, config.progress_pending_batches));
    }

    pub(crate) fn combat_entity(&self, item: i64) -> Option<CombatEntity> {
        let ball = self.ball(item)?;
        if ball.id <= 0 || ball.type_id <= 0 { return None; }
        let generation = self.combat_membership_generation(item)?;
        Some(CombatEntity { item_id: ball.id, type_id: ball.type_id, incarnation: incarnation(self.combat_facts.as_ref()?.runtime_epoch(), generation),
            character_id: ball.char_id.filter(|id| *id > 0),
            corporation_id: (ball.corp_id > 0).then_some(ball.corp_id),
            alliance_id: (ball.alliance_id > 0).then_some(ball.alliance_id), faction_id: None })
    }

    pub(crate) fn prepare_combat_source(&mut self, source_id: i64, module_id: Option<i64>,
        effect_id: Option<i64>, weapon_type_id: Option<i32>, origin: FactOrigin,
        generation: u64, sequence: u64, first_sequence: u64,
        guard: impl FnOnce(&System) -> bool) -> Result<CombatSource, Refusal> {
        if !guard(self) || module_id.is_some_and(|id| id <= 0) || effect_id.is_some_and(|id| id <= 0)
            || weapon_type_id.is_some_and(|id| id <= 0) { return Err(Refusal::Invalid); }
        if self.combat_phase(source_id) != Some(super::CombatPhase::Live) { return Err(Refusal::Invalid); }
        self.observe_combat_utc()?;
        self.ensure_combat_facts();
        let entity = self.combat_entity(source_id).ok_or(Refusal::Invalid)?;
        let controller = if let Some(drone) = self.drone(source_id) {
            drone.controller_owner().and_then(|owner| self.pilot_ball(owner))
                .filter(|ball| Some(ball.id) == drone.controller() && ball.char_id == drone.controller_owner())
        } else if self.installed_squadron(source_id).is_some() {
            self.control_snapshot(source_id).and_then(|control| {
                control.controller_owner.and_then(|owner| self.pilot_ball(owner))
                    .filter(|ball| Some(ball.id) == control.controller && ball.char_id == control.controller_owner)
            })
        } else {
            self.ball(source_id).and_then(|ball| ball.char_id)
                .and_then(|pilot| self.pilot_ball(pilot)).filter(|ball| ball.id == source_id)
        };
        if (self.drone(source_id).is_some() || self.installed_squadron(source_id).is_some() || entity.character_id.is_some()) && controller.is_none() {
            return Err(Refusal::Invalid);
        }
        let (ship_id, ship_type, character, corporation, alliance) = controller.map(|ball| (
            ball.id, ball.type_id, ball.char_id.filter(|id| *id > 0),
            (ball.corp_id > 0).then_some(ball.corp_id), (ball.alliance_id > 0).then_some(ball.alliance_id),
        )).unwrap_or((0, 0, None, None, None));
        let npc_security_multiplier = if character.is_some() {
            let raw = self.with_combat_fit(ship_id, |fit, _, _| fit.dogma.value(Key::Char, ATTR_SECURITY_STATUS_KILL_BONUS));
            let Some(multiplier) = raw.and_then(FrozenMultiplier::new) else { return Err(Refusal::Invalid); };
            Some(multiplier)
        } else { None };
        let context = FactContext { corporation_id: corporation, alliance_id: alliance, faction_id: None,
            ship_id: character.map(|_| ship_id), ship_type_id: character.map(|_| ship_type),
            system_id: (self.id > 0).then_some(self.id), station_id: None, origin };
        let controller_incarnation = if character.is_some() {
            Some(self.combat_entity(ship_id).ok_or(Refusal::Invalid)?.incarnation)
        } else { None };
        let source_is_npc = self.is_npc(source_id) && self.drone(source_id).is_none();
        let controller_assembly_id = character.and_then(|_| {
            (self.persistent_generation(ship_id) == self.combat_membership_generation(ship_id))
                .then(|| self.ship_assembly(ship_id)).flatten()
        });
        let source = CombatSource { actual_actor_character: character, entity, context, source_is_npc, npc_security_multiplier, controller_incarnation, controller_assembly_id, module_id, effect_id,
            weapon_type_id, activation: incarnation(self.combat_facts.as_ref().expect("ledger initialized").runtime_epoch(), generation), sequence };
        let facts = self.combat_facts.as_mut().expect("ledger initialized");
        facts.register_source(source.activation, generation, first_sequence)?;
        facts.reserve_attempt(&source)?;
        Ok(source)
    }

    pub(crate) fn finish_combat_attempt(&mut self, source: &CombatSource) {
        if let Some(facts) = self.combat_facts.as_mut() { facts.finish_attempt(source); }
    }
    pub(crate) fn attach_crime_attempt(&mut self, source: &CombatSource, attempt: crate::services::crimewatch::law::CrimeAttempt) -> bool {
        self.combat_facts.as_mut().is_some_and(|facts| facts.attach_crime(source, attempt))
    }

    pub(crate) fn finish_crime_attempt(&mut self, source: &CombatSource, key: &str, disposition: crate::services::crimewatch::law::CrimeDisposition) -> bool {
        self.combat_facts.as_mut().is_some_and(|facts| facts.finish_crime(source, key, disposition))
    }

    pub(crate) fn retained_crimes(&self, source: &CombatSource) -> Vec<crate::services::crimewatch::law::CrimeAttempt> {
        self.combat_facts.as_ref().map(|facts| facts.retained_crimes(source)).unwrap_or_default()
    }
    pub(crate) fn retained_crimes_for_owner(&self, owner: i64) -> Vec<crate::services::crimewatch::law::CrimeAttempt> {
        self.combat_facts.as_ref().map(|facts| facts.retained_crimes_for_owner(owner)).unwrap_or_default()
    }
    pub(crate) fn finish_retained_crime(&mut self, owner: i64, key: &str, event: &crate::lua::events::GameEvent, disposition: crate::services::crimewatch::law::CrimeDisposition) -> bool {
        let Some(attempt) = self.retained_crimes_for_owner(owner).into_iter().find(|attempt| attempt.key() == key && attempt.event() == event) else { return false; };
        let source = attempt.source();
        self.finish_crime_attempt(&source, key, disposition)
    }

    pub(crate) fn retire_combat_source(&mut self, generation: u64) -> Result<(), Refusal> {
        let facts = self.combat_facts.as_mut().ok_or(Refusal::Invalid)?;
        let activation = incarnation(facts.runtime_epoch(), generation);
        facts.retire_source(activation, generation)
    }

    /// End body ownership even if admission refused before registration.
    pub(in crate::space) fn retire_body_combat_source(&mut self, source_id: i64) {
        let Some(record) = self.actor_combat.get_mut(&source_id) else { return };
        let generation = record.body_source_generation.take();
        record.source_sequence = 0;
        // Registration can be absent after a refused admission; cleanup is best-effort.
        if let Some(generation) = generation { let _ = self.retire_combat_source(generation); }
    }

    pub(crate) fn npc_death_context(&self, item: i64, token: u64, generation: u64)
        -> Option<std::sync::Arc<crate::services::combat::groups_health::death::NpcDeathContext>> {
        let record = self.actor_combat.get(&item)?;
        if record.membership_generation != generation || record.phase != (super::CombatPhase::Dying { token }) { return None; }
        match record.pending.as_ref()? {
            super::PendingCombat::Dying { token: stored, generation: current, npc_context, .. }
                if *stored == token && *current == generation => npc_context.clone(),
            _ => None,
        }
    }

    pub(crate) fn install_npc_death_context(&mut self, item: i64, token: u64, generation: u64,
        context: std::sync::Arc<crate::services::combat::groups_health::death::NpcDeathContext>) -> bool {
        let Some(record) = self.actor_combat.get_mut(&item) else { return false };
        if record.membership_generation != generation || record.phase != (super::CombatPhase::Dying { token }) { return false; }
        match record.pending.as_mut() {
            Some(super::PendingCombat::Dying { token: stored, generation: current, npc_context, .. })
                if *stored == token && *current == generation && npc_context.is_none() => {
                    *npc_context = Some(context);
                    true
                }
            _ => false,
        }
    }

    pub(crate) fn player_loss_context(&self, item: i64, token: u64, generation: u64)
        -> Option<std::sync::Arc<crate::services::ship::loss::facts::PlayerLossContext>> {
        let record = self.actor_combat.get(&item)?;
        if record.membership_generation != generation || record.phase != (super::CombatPhase::Dying { token }) { return None; }
        match record.pending.as_ref()? {
            super::PendingCombat::Dying { token: stored, generation: current, player_context, .. }
                if *stored == token && *current == generation => player_context.clone(),
            _ => None,
        }
    }

    pub(crate) fn install_player_loss_context(&mut self, item: i64, token: u64, generation: u64,
        context: std::sync::Arc<crate::services::ship::loss::facts::PlayerLossContext>) -> bool {
        let Some(record) = self.actor_combat.get_mut(&item) else { return false };
        if record.membership_generation != generation || record.phase != (super::CombatPhase::Dying { token }) { return false; }
        match record.pending.as_mut() {
            Some(super::PendingCombat::Dying { token: stored, generation: current, player_context, .. })
                if *stored == token && *current == generation && player_context.is_none() => {
                    *player_context = Some(context);
                    true
                }
            _ => false,
        }
    }
}
