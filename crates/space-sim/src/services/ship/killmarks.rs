//! Admitted automatic killmark policy and the immutable loss receipt. The
//! original controlling physical hull lifetime, not its current owner or pilot,
//! is the only award candidate. Settlement owns the existing loss transaction.
use std::num::NonZeroI64;
use crate::{lua::{self, content::PinnedPolicy}, services::{ship::loss::LossInput}}; use infinity_service::facts::FactOrigin; use infinity_service::call::CallError;
use infinity_sde::Sde;
use infinity_storage::dao::items::{parent_locks::LockedItems, ship_kill_counts::{self, Increment}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoAward { Unavailable, Victim, Source, Corporation, Ineligible }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub ship: i64, pub type_id: i32, pub assembly: NonZeroI64, pub controller: i64,
    pub activation: [u8; 16], pub sequence: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PolicyIdentity { pub namespace: String, pub version: String, pub fingerprint: [u8; 32] }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Award { Applied { before: i64, after: i64 }, AtLimit, NoAward(NoAward) }
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KillmarkReceipt { pub policy: Option<PolicyIdentity>, pub candidate: Option<Candidate>, pub award: Award }

#[derive(Clone)]
pub(crate) enum Plan {
    Unprepared,
    Unavailable,
    Ready { pin: PinnedPolicy, candidate: Result<Candidate, NoAward> },
}
impl Plan {
    pub(crate) fn candidate(&self) -> Option<Candidate> {
        match self { Self::Ready { candidate: Ok(candidate), .. } => Some(*candidate), _ => None }
    }
    fn identity(&self) -> Option<PolicyIdentity> {
        match self { Self::Ready { pin, .. } => Some(PolicyIdentity { namespace: pin.namespace().to_owned(), version: pin.version().to_owned(), fingerprint: *pin.fingerprint() }), _ => None }
    }
    pub(crate) fn valid_receipt(&self, receipt: &KillmarkReceipt) -> bool {
        if receipt.policy != self.identity() || receipt.candidate != self.candidate() { return false; }
        match (self, &receipt.award) {
            (Self::Unavailable, Award::NoAward(NoAward::Unavailable)) => true,
            (Self::Ready { candidate: Err(expected), .. }, Award::NoAward(actual)) => expected == actual,
            (Self::Ready { candidate: Ok(_), .. }, Award::Applied { before, after }) => *before >= 0 && before.checked_add(1) == Some(*after),
            (Self::Ready { candidate: Ok(_), .. }, Award::AtLimit | Award::NoAward(NoAward::Ineligible)) => true,
            _ => false,
        }
    }
    pub(crate) async fn apply(&self, ex: &(impl infinity_storage::Executor + ?Sized), locks: &LockedItems<'_>) -> Result<KillmarkReceipt, CallError> {
        let award = match self {
            Self::Unprepared => return Err(CallError::Internal(anyhow::anyhow!("killmark plan not prepared"))),
            Self::Unavailable => Award::NoAward(NoAward::Unavailable),
            Self::Ready { candidate: Err(reason), .. } => Award::NoAward(*reason),
            Self::Ready { candidate: Ok(candidate), .. } => match ship_kill_counts::increment_for_assembly(ex, candidate.ship, candidate.type_id, candidate.assembly, locks).await.map_err(infinity_service::call::db_err)? {
                Increment::Applied { before, after } => Award::Applied { before, after },
                Increment::AtLimit => { tracing::warn!(target: "infinity_server::services::ship::killmarks", ship = candidate.ship, "ship killmark count is at its limit"); Award::AtLimit },
                Increment::Ineligible => Award::NoAward(NoAward::Ineligible),
            },
        };
        Ok(KillmarkReceipt { policy: self.identity(), candidate: self.candidate(), award })
    }
}
/// Refresh from current physical custody after a committed award, under the
/// caller's existing market guard. Never replay the receipt's old count.
pub(crate) async fn refresh(db: &crate::db::Db, world: &crate::space::World, receipt: &KillmarkReceipt) -> Result<(), CallError> {
    if !matches!(receipt.award, Award::Applied { .. }) { return Ok(()); }
    let Some(candidate) = receipt.candidate else { return Ok(()); };
    let Some(stored) = infinity_storage::dao::items::ship_appearance::load(db, candidate.ship).await.map_err(infinity_service::call::db_err)? else { return Ok(()); };
    if stored.hull.type_id != candidate.type_id || stored.assembly != Some(candidate.assembly)
        || stored.hull.flag_id != 0 || world.sde().map.system(stored.hull.location_id).is_none() { return Ok(()); }
    let hull = stored.hull;
    let fence = world.with(hull.location_id, move |s| {
        if s.ship_assembly(candidate.ship) != Some(candidate.assembly) { return None; }
        s.capture_appearance(candidate.ship).filter(|fence| fence.owner == hull.owner_id && fence.type_id == hull.type_id)
    }).await.flatten();
    let changed = super::appearance::AppearanceChanged { fence, patch: crate::space::system::appearance::Patch {
        dirt_timestamp: None, player_kills: Some(stored.player_kills),
    } };
    super::appearance::publish_changed(world, changed).await;
    Ok(())
}


/// Freeze and admit the current package outside the loss transaction.
pub(in crate::services) fn prepare(input: &LossInput, sde: &Sde, positive_lethal: bool) -> Result<Plan, CallError> {
    if !lua::enabled() { return Ok(Plan::Unavailable); }
    let pin = loop {
        let pin = match lua::content_policy(lua::content::killmarks::NAMESPACE) {
            Ok(pin) => pin,
            Err(CallError::Internal(error)) if error.downcast_ref::<lua::reload::HostUnavailable>().is_some() => return Ok(Plan::Unavailable),
            Err(error) => return Err(error),
        };
        // HOST is a OnceLock: after content_policy succeeds, an admission error
        // can only mean publication raced this snapshot; obtain the new one.
        if let Ok(admitted) = lua::admit_content(&pin) { break admitted.policy().clone(); }
    };
    let rules = pin.killmarks().ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid killmark policy domain")))?;
    let candidate = (|| {
        let victim = input.victim;
        let victim_character = victim.character_id.filter(|id| *id > 0).ok_or(NoAward::Victim)?;
        let kind = sde.types.get(victim.type_id).ok_or(NoAward::Victim)?;
        if kind.category_id != Some(infinity_core::consts::CATEGORY_SHIP)
            || kind.group_id.is_none_or(|group| rules.excluded_victim_groups.contains(&group))
            || input.context.ship_id != Some(victim.item_id) || input.context.ship_type_id != Some(victim.type_id) {
            return Err(NoAward::Victim);
        }
        let facts = input.source.facts.ok_or(NoAward::Source)?;
        let character = facts.actual_actor_character.filter(|id| *id > 0).ok_or(NoAward::Source)?;
        let controller = facts.controller_entity().ok_or(NoAward::Source)?;
        let assembly = facts.controller_assembly_id.filter(|id| id.get() > 0).ok_or(NoAward::Source)?;
        if !positive_lethal || input.source.force_origin.is_some() || facts.source_is_npc
            || facts.context.origin != FactOrigin::Natural || input.context.origin != FactOrigin::Natural
            || character == victim_character || controller.item_id <= 0 || controller.type_id <= 0
            || sde.types.get(controller.type_id).is_none_or(|ty| ty.category_id != Some(infinity_core::consts::CATEGORY_SHIP))
            || facts.entity.item_id <= 0 || facts.entity.type_id <= 0
            || facts.entity.character_id.is_some_and(|id| id != character || facts.entity.item_id != controller.item_id)
            || input.source.attacker_ball_id.is_some_and(|id| id != facts.entity.item_id)
            || input.source.attacker_id.is_some_and(|id| id != character)
            || input.source.source_ship_id.is_some_and(|id| id != controller.item_id && id != facts.entity.item_id)
            || input.source.source_ship_type.is_some_and(|id| id != controller.type_id && id != facts.entity.type_id) {
            return Err(NoAward::Source);
        }
        let corporation = facts.context.corporation_id.filter(|id| *id > 0).ok_or(NoAward::Corporation)?;
        let victim_corporation = victim.corporation_id.filter(|id| *id > 0).ok_or(NoAward::Corporation)?;
        if input.context.corporation_id != Some(victim_corporation) || corporation == victim_corporation { return Err(NoAward::Corporation); }
        Ok(Candidate { ship: controller.item_id, type_id: controller.type_id, assembly, controller: character,
            activation: facts.activation, sequence: facts.sequence })
    })();
    Ok(Plan::Ready { pin, candidate })
}

#[cfg(all(test, feature = "tests-ships"))] mod tests;
