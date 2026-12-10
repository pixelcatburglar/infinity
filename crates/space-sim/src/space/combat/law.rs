//! Resident legal inputs of one actor combat record.
//!
//! The slot is the only legal readiness a hull carries. It is installed with
//! the combat record and replaced only by an exact held token after a rare
//! mutation commits, or by a cold bind that already holds the world's read
//! fence. Recurring combat never queries it and never waits on it. Native
//! pilot, damage and loss fields stay on the combat record itself.
//!
//! NPC component facts come from the startup projection of
//! `sde_native.spacecomponentsbytype`. A type with no `enforceCriminalFlag`
//! component is `None`; a present component stores the two flags the client
//! reads. Missing data is never invented as a flag.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Startup facts of one type's `enforceCriminalFlag` component.
///
/// `None` means the type has no such component. A present component always
/// carries both flags; the client reads them as attributes of that object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NpcComponent {
    pub(crate) enforce_suspect: bool,
    pub(crate) enforce_criminal: bool,
}

/// One interval of a mutual war that can affect a resident hull.
///
/// Pending starts and cooldown finishes are kept: evaluation compares the
/// actual time, so a job that has not run yet cannot hide a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WarInterval {
    pub(crate) war_id: i64,
    pub(crate) declared_by: i64,
    pub(crate) against: i64,
    pub(crate) starts_at: i64,
    pub(crate) finishes_at: Option<i64>,
}

/// Who the resident hull's law is about. A corporation id is never stored as
/// a character, and a deleted character keeps its historical identity.
#[derive(Clone, Debug)]
pub(crate) enum OwnerKind {
    Character { character: i64, corporation: i64, alliance: Option<i64>, friendly_fire: infinity_storage::dao::corporations::aggression::Settings, security: Arc<SecurityFact> },
    PlayerCorporation { corporation: i64, alliance: Option<i64>, friendly_fire: infinity_storage::dao::corporations::aggression::Settings },
    Npc { corporation: i64, component: Option<NpcComponent> },
    Historical { character: i64 },
    /// The hull's item owner is the unowned sentinel. It is not a character,
    /// a player corporation, or a startup NPC corporation.
    Unowned,
}

/// Confirmed legal inputs of one resident hull.
#[derive(Clone, Debug)]
pub(crate) struct LawInputs {
    pub(crate) owner: OwnerKind,
    pub(crate) wars: Vec<WarInterval>,
}

/// One character's confirmed security scalar, shared by every resident hull
/// that belongs to that character.
///
/// Version 0 is unpublished. A nonzero even version is ready. An odd version
/// is a write that has not proved its result. Readers load the version, the
/// bits and the version again; they return a value only when both versions
/// match and are even. Every load and store is sequentially consistent.
#[derive(Debug)]
pub(crate) struct SecurityFact {
    character: i64,
    version: AtomicU64,
    bits: AtomicU64,
}

impl SecurityFact {
    pub(crate) fn new(character: i64) -> Arc<Self> {
        Arc::new(Self { character, version: AtomicU64::new(0), bits: AtomicU64::new(0) })
    }

    /// Create an unresolved fact for a freshly reserved writer version.
    pub(crate) fn new_writer(character: i64, odd: u64) -> Option<Arc<Self>> {
        (odd % 2 == 1).then(|| Arc::new(Self { character, version: AtomicU64::new(odd), bits: AtomicU64::new(0) }))
    }

    pub(crate) fn character(&self) -> i64 { self.character }

    /// Mark this exact reserved odd version unresolved. A stale receipt cannot
    /// reopen a later version.
    pub(crate) fn begin(&self, odd: u64) -> bool {
        odd % 2 == 1 && self.version.compare_exchange(odd.saturating_sub(1), odd, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }

    /// Publish the exact returned value under the even version that follows `odd`.
    pub(crate) fn publish(&self, odd: u64, value: f64) -> bool {
        let even = match odd.checked_add(1) { Some(even) if even % 2 == 0 && value.is_finite() => even, _ => return false };
        if self.version.load(Ordering::SeqCst) != odd { return false; }
        self.bits.store(value.to_bits(), Ordering::SeqCst);
        self.version.compare_exchange(odd, even, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }

    /// Leave the reserved odd version unresolved. Overflow and a failed proof use this.
    pub(crate) fn seal(&self, odd: u64) {
        let _ = self.version.compare_exchange(odd.saturating_sub(1), odd, Ordering::SeqCst, Ordering::SeqCst);
    }
    /// The confirmed finite value, or `None` while unpublished, unresolved or torn.
    pub(crate) fn confirmed(&self) -> Option<f64> {
        let first = self.version.load(Ordering::SeqCst);
        if first == 0 || first % 2 == 1 { return None; }
        let value = f64::from_bits(self.bits.load(Ordering::SeqCst));
        let second = self.version.load(Ordering::SeqCst);
        (first == second && value.is_finite()).then_some(value)
    }
}

/// Commit and write state of one rare law mutation attempt.
///
/// The root registers this value in the transaction outbox. The database
/// runner invokes the outbox's synchronous `AfterCommit` only after COMMIT has
/// released the connection's row locks, and that callback marks the latch
/// before any post-commit dispatch runs. A dispatch error therefore cannot
/// turn a committed attempt into an unproved one.
///
/// `written` is set by the operation itself immediately before its first
/// persistent statement. It is the only evidence that a rolled-back attempt
/// may still have written, so a generic error is never treated as proof that
/// nothing happened.
pub(crate) struct LawAttempt {
    written: AtomicBool,
    committed: AtomicBool,
}

impl LawAttempt {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { written: AtomicBool::new(false), committed: AtomicBool::new(false) })
    }

    /// The operation is about to issue its first persistent statement.
    pub(crate) fn mark_written(&self) { self.written.store(true, Ordering::SeqCst); }

    pub(crate) fn written(&self) -> bool { self.written.load(Ordering::SeqCst) }

    pub(crate) fn mark_committed(&self) { self.committed.store(true, Ordering::SeqCst); }

    pub(crate) fn committed(&self) -> bool { self.committed.load(Ordering::SeqCst) }
}

/// Legal readiness of one resident combat record.
#[derive(Clone, Debug)]
pub(crate) enum LawSlot {
    /// Confirmed inputs at `generation`.
    Current { generation: u64, inputs: LawInputs },
    /// A rare mutation owns the record until its exact token installs or a proof replaces it.
    Held { token: u64, generation: u64 },
    /// The last operation could not prove a result. Hot reads refuse.
    Unavailable { generation: u64 },
}

impl LawSlot {
    pub(crate) fn unavailable() -> Self { Self::Unavailable { generation: 0 } }

    pub(crate) fn generation(&self) -> u64 {
        match self {
            Self::Current { generation, .. } | Self::Held { generation, .. } | Self::Unavailable { generation } => *generation,
        }
    }

    /// Hand a confirmed record to `token`. Only a current record is held.
    fn hold(&mut self, token: u64) -> bool {
        let generation = match self {
            Self::Current { generation, .. } => *generation,
            _ => return false,
        };
        *self = Self::Held { token, generation };
        true
    }

    /// Put the exact prior inputs back through the holding token.
    fn restore(&mut self, token: u64, inputs: LawInputs) -> bool {
        let generation = match self {
            Self::Held { token: held, generation } if *held == token => *generation,
            _ => return false,
        };
        *self = Self::Current { generation, inputs };
        true
    }

    /// Install committed inputs through the holding token and advance the
    /// generation so an older job cannot be reused.
    fn install(&mut self, token: u64, inputs: LawInputs) -> bool {
        let generation = match self {
            Self::Held { token: held, generation } if *held == token => *generation,
            _ => return false,
        };
        *self = Self::Current { generation: generation.saturating_add(1), inputs };
        true
    }

    /// Bind confirmed cold inputs onto a record that has none yet.
    fn bind_cold(&mut self, inputs: LawInputs) -> bool {
        if !matches!(self, Self::Unavailable { .. }) { return false; }
        let generation = self.generation().saturating_add(1).max(1);
        *self = Self::Current { generation, inputs };
        true
    }

    /// A transaction whose commit is unknown stops answering.
    fn abandon(&mut self, token: u64) -> bool {
        let generation = match self {
            Self::Held { token: held, generation } if *held == token => *generation,
            _ => return false,
        };
        *self = Self::Unavailable { generation };
        true
    }
}
/// Owners a rare mutation must acknowledge. `hold_law` sorts and deduplicates.
#[derive(Clone, Debug)]
pub(crate) struct LawScope {
    pub(crate) characters: Vec<i64>,
    pub(crate) corporations: Vec<i64>,
    pub(crate) alliances: Vec<i64>,
    pub(crate) war_owners: Vec<i64>,
}

impl LawScope {
    fn normalize(&mut self) {
        for ids in [&mut self.characters, &mut self.corporations, &mut self.alliances, &mut self.war_owners] {
            ids.sort_unstable();
            ids.dedup();
        }
    }
}

fn affected(inputs: &LawInputs, scope: &LawScope) -> bool {
    let owner = match &inputs.owner {
        OwnerKind::Character { character, corporation, alliance, .. } =>
            scope.characters.binary_search(character).is_ok()
            || scope.corporations.binary_search(corporation).is_ok()
            || alliance.is_some_and(|id| scope.alliances.binary_search(&id).is_ok()),
        OwnerKind::PlayerCorporation { corporation, alliance, .. } =>
            scope.corporations.binary_search(corporation).is_ok()
            || alliance.is_some_and(|id| scope.alliances.binary_search(&id).is_ok()),
        OwnerKind::Historical { character } => scope.characters.binary_search(character).is_ok(),
        OwnerKind::Npc { .. } | OwnerKind::Unowned => false,
    };
    owner || inputs.wars.iter().any(|war|
        scope.war_owners.binary_search(&war.declared_by).is_ok() || scope.war_owners.binary_search(&war.against).is_ok())
}


/// What one running actor acknowledged before a rare mutation may write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeldClaim {
    pub(crate) system: i64,
    pub(crate) incarnation: u64,
    pub(crate) item: i64,
    pub(crate) membership: u64,
    pub(crate) generation: u64,
    pub(crate) token: u64,
}

impl crate::space::System {
    pub(crate) fn incarnation(&self) -> u64 { self.actor_incarnation() }
    /// Whether this exact resident combat membership has confirmed law.
    pub(crate) fn has_current_law(&self, item: i64, membership: u64) -> bool {
        self.actor_combat.get(&item).is_some_and(|record|
            record.membership_generation == membership && matches!(&record.law, LawSlot::Current { .. }))
    }
    /// Borrow the confirmed owner facts; held or unavailable law cannot grant legal fire.
    pub(crate) fn current_law_owner(&self, item: i64) -> Option<&OwnerKind> {
        match &self.actor_combat.get(&item)?.law {
            LawSlot::Current { inputs, .. } => Some(&inputs.owner),
            _ => None,
        }
    }

    /// Hold the current records named by `scope`. Prior inputs stay with the
    /// claim so a refused mutation can put them back. The caller is outside
    /// every database transaction.
    pub(crate) fn hold_law(&mut self, token: u64, scope: &LawScope) -> Vec<(HeldClaim, LawInputs)> {
        let mut scope = scope.clone();
        scope.normalize();
        let incarnation = self.incarnation();
        let mut claims = Vec::new();
        for (item, record) in self.actor_combat.iter_mut() {
            let (generation, inputs) = match &record.law {
                LawSlot::Current { generation, inputs } => (*generation, inputs.clone()),
                _ => continue,
            };
            if !affected(&inputs, &scope) { continue; }
            let claim = HeldClaim {
                system: self.id, incarnation, item: *item,
                membership: record.membership_generation, generation, token,
            };
            record.law.hold(token);
            claims.push((claim, inputs));
        }
        claims
    }

    /// Put the exact prior inputs back. Only the token that held the record,
    /// and only before that mutation wrote, may do this.
    pub(crate) fn restore_law(&mut self, item: i64, membership: u64, token: u64, inputs: LawInputs) -> bool {
        let Some(record) = self.actor_combat.get_mut(&item) else { return false };
        if record.membership_generation != membership { return false; }
        record.law.restore(token, inputs)
    }

    /// Install committed inputs on the exact held record. A changed
    /// membership or incarnation refuses; it does not guess a replacement.
    pub(crate) fn install_committed_law(&mut self, item: i64, membership: u64, incarnation: u64, token: u64, inputs: LawInputs) -> bool {
        if self.incarnation() != incarnation { return false; }
        let Some(record) = self.actor_combat.get_mut(&item) else { return false };
        if record.membership_generation != membership { return false; }
        let (corporation,alliance)=crate::services::crimewatch::law::ball_affiliation(&inputs.owner);
        let installed=record.law.install(token, inputs);
        if installed {self.refresh_skyhook_affiliation(item,corporation,alliance);}
        installed
    }

    /// Bind confirmed cold inputs onto a record that has no confirmed law yet.
    pub(crate) fn bind_cold_law(&mut self, item: i64, membership: u64, inputs: LawInputs) -> bool {
        let Some(record) = self.actor_combat.get_mut(&item) else { return false };
        if record.membership_generation != membership { return false; }
        record.law.bind_cold(inputs)
    }

    /// A transaction whose commit is unknown. The held record stops answering
    /// until a later cold bind or a proved publication.
    pub(crate) fn abandon_law(&mut self, item: i64, membership: u64, token: u64) -> bool {
        let Some(record) = self.actor_combat.get_mut(&item) else { return false };
        if record.membership_generation != membership { return false; }
        record.law.abandon(token)
    }
}
/// One accepted illegal offense, frozen from the actor's current law before
/// the native payload finishes. The law aggressor is the hull owner, never
/// the report attribution. A corporation target carries no character right.
pub(crate) struct AcceptedOffense {
    pub(crate) event: crate::lua::events::GameEvent,
    pub(crate) key: String,
}

impl crate::space::System {
    /// Decide one genuinely accepted attempt from the borrowed actor state.
    /// `None` is lawful, an NPC source, or a target that is not a player
    /// character or a player corporation. Refusal is a missing law or safety
    /// fact, and it happens before any new cost.
    pub(crate) fn accept_offense(&self, source: &crate::space::combat_facts::CombatSource, target: i64, target_incarnation: [u8; 16], _illegal: bool) -> Result<Option<AcceptedOffense>, crate::space::combat_facts::Refusal> {
        if source.source_is_npc || self.is_npc(source.entity.item_id) { return Ok(None); }
        let law_owner = if self.drone(source.entity.item_id).is_some() {
            let Some(controller) = source.controller_entity() else {
                return Err(crate::space::combat_facts::Refusal::SafetyUnavailable);
            };
            let Some(character) = controller.character_id else {
                return Err(crate::space::combat_facts::Refusal::SafetyUnavailable);
            };
            if source.actual_actor_character != Some(character) { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); }
            let current_ship = self.pilot_ball(character).is_some_and(|ball| ball.id == controller.item_id);
            let ball_matches = self.ball(controller.item_id).is_some_and(|ball|
                ball.char_id == Some(character) && ball.type_id == controller.type_id);
            let entity_matches = self.combat_entity(controller.item_id).is_some_and(|entity| entity.incarnation == controller.incarnation);
            let assembly_matches = source.controller_assembly_id.is_none_or(|assembly|
                self.persistent_generation(controller.item_id) == self.combat_membership_generation(controller.item_id)
                    && self.ship_assembly(controller.item_id) == Some(assembly));
            if !(current_ship && ball_matches && entity_matches && assembly_matches) {
                return Err(crate::space::combat_facts::Refusal::SafetyUnavailable);
            }
            controller.item_id
        } else { source.entity.item_id };
        let inputs = match self.actor_combat.get(&law_owner).map(|record| &record.law) {
            Some(LawSlot::Current { inputs, .. }) => inputs,
            _ => return Err(crate::space::combat_facts::Refusal::SafetyUnavailable),
        };
        let OwnerKind::Character { character, .. } = &inputs.owner else { return Ok(None); };
        let target_entity = self.combat_entity(target).ok_or(crate::space::combat_facts::Refusal::Invalid)?;
        if target_entity.incarnation != target_incarnation { return Err(crate::space::combat_facts::Refusal::Invalid); }
        let Some(LawSlot::Current { inputs: target_inputs, .. }) = self.actor_combat.get(&target).map(|record| &record.law) else { return Err(crate::space::combat_facts::Refusal::SafetyUnavailable); };
        let system_security = self.sde().and_then(|sde| sde.map.system(self.id)).and_then(|row| row.security).unwrap_or(0.0);
        let Some(target_owner) = crate::services::crimewatch::admit(inputs, target_inputs, self.combat_observed_time(), system_security, source.effect_id.unwrap_or(0))? else { return Ok(None); };
        let right_expiry = match &target_owner { crate::lua::events::combat::AcceptedOwner::Character { expiry, .. } => *expiry, crate::lua::events::combat::AcceptedOwner::Corporation { .. } => None };
        let settlement = crate::lua::events::combat::SettlementId {
            source_instance: source.activation, generation: u64::from_be_bytes(source.activation[8..].try_into().expect("fixed activation")),
            sequence: source.sequence, target_id: target_entity.item_id, target_incarnation,
        };
        let region = self.sde().and_then(|sde| sde.map.system(self.id)).and_then(|row| row.region_id).filter(|id| *id > 0);
        let event = crate::lua::events::GameEvent::CrimeAccepted {
            char_id: *character, context: source.context, source: source.entity, target: target_entity,
            module_id: source.module_id, weapon_type_id: source.weapon_type_id, effect_id: source.effect_id,
            settlement, aggressor: *character, target_owner, occurred_at: self.combat_observed_time(),
            system_id: self.id, region_id: region, penalty: infinity_config::game().crimewatch.security_loss_aggression, right_expiry,
        };
        let key = crate::db::outbox::SourceKey::canonical("CrimeAccepted", format!("{}:{}:{}:{}:{}", hex(source.activation), settlement.generation, source.sequence, target_entity.item_id, hex(target_incarnation)), 0);
        Ok(Some(AcceptedOffense { event, key: key.as_str().to_owned() }))
    }
}

fn hex(bytes: [u8; 16]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for byte in bytes { out.push(DIGITS[(byte >> 4) as usize] as char); out.push(DIGITS[(byte & 0x0f) as usize] as char); }
    out
}

#[cfg(all(test, any(feature = "tests-space", feature = "tests-combat")))] mod tests;
