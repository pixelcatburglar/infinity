//! Abandoned-squadron custody: the player's Abandon and the in-space Scoop.
//! Both operations run the same Owner capture, native transaction, Seal and
//! post-commit actor publication as the tube lifecycle. The squadron keeps its
//! physical item, quantity and roster; only its control, tube binding and
//! custody change. `game.items` remains the sole item authority.

use std::sync::Arc;

use infinity_core::consts::{CATEGORY_FIGHTER, FLAG_CARGO, FLAG_FIGHTER_BAY, FLAG_FLEET_HANGAR};

use infinity_storage::dao::fighters::{self, tubes::Tube};
use infinity_storage::dao::items::loading::ItemQuery;
use crate::db::outbox::Outbox;
use crate::db::{Db, Transaction};
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_service::identity::Identity;
use infinity_service::items::load_items;
use crate::space::combat::squadron::InstallIdentity;
use crate::space::fighters::tubes::{EMPTY, INSPACE};
use crate::space::World;

use super::{admission, inventory, owned, returning};

fn refuse() -> CallError { notify_error(infinity_core::messages::fighters::UNAVAILABLE) }

/// Which custody operation one retained capture owns. The durable record and
/// item captured at admission travel with it so the actor turn and the write
/// transaction revalidate the same originals.
#[derive(Clone)]
pub(super) enum CustodyKind {
    Abandon { ship: i64, owner: i64, tube: i32, system: i64, item: infinity_storage::dao::items::loading::Item, record: fighters::Squadron },
    Scoop { owner: i64, ship: i64, flag: i32, system: i64, item: infinity_storage::dao::items::loading::Item },
}

impl CustodyKind {
    /// The hull lane this capture belongs to.
    pub(super) fn ship(&self) -> i64 {
        match self { Self::Abandon { ship, .. } | Self::Scoop { ship, .. } => *ship }
    }
    /// The squadron the capture freezes.
    pub(super) fn squadron(&self) -> i64 {
        match self { Self::Abandon { item, .. } | Self::Scoop { item, .. } => item.item_id }
    }
    /// The origin system both operations must stay inside.
    pub(super) fn system(&self) -> i64 {
        match self { Self::Abandon { system, .. } | Self::Scoop { system, .. } => *system }
    }

    /// Actor-side admission: the exact live control, squadron and ball state
    /// matching this capture's durable originals. Returns the installed
    /// membership, installation, baseline identity and ball token.
    pub(super) fn capture(&self, actor: &mut crate::space::System) -> Option<(u64, u64, Arc<InstallIdentity>, crate::space::system::observers::BallToken)> {
        let squadron_id = self.squadron();
        let control = actor.control_snapshot(squadron_id)?;
        match self {
            Self::Abandon { ship, owner, tube, system, item, record } => {
                if control.owner != *owner || control.controller != Some(*ship) || control.controller_owner != Some(*owner) { return None; }
                let (squadron, _, membership) = actor.installed_squadron(squadron_id)?;
                let installation = squadron.installation()?;
                let identity = squadron.identity()?;
                if membership != control.membership || squadron.live() == 0
                    || !crate::space::fighters::contact_free(actor, squadron_id)
                    || actor.combat_phase(squadron_id) != Some(crate::space::combat::CombatPhase::Live)
                    || identity.item != squadron_id || identity.system != *system || identity.owner != item.owner_id
                    || identity.type_id != item.type_id || !item.singleton || !identity.singleton
                    || identity.roster_generation != record.roster_generation || identity.control_epoch != record.control_epoch
                    || identity.content_namespace != record.content_namespace || identity.content_version != record.content_version
                    || identity.controller_ship != Some(*ship) || identity.controller_character != Some(*owner)
                    || identity.tube_flag != Some(*tube) {
                    return None;
                }
                let ball = actor.capture_ball(squadron_id)?;
                Some((membership, installation, identity, ball))
            }
            Self::Scoop { owner, ship, system, item, .. } => {
                let scooper = actor.sampled_ball(*ship)?;
                if scooper.char_id != Some(*owner) || scooper.mode == crate::space::MODE_WARP || scooper.cloak != 0 { return None; }
                let craft = actor.sampled_ball(squadron_id)?;
                if craft.mode == crate::space::MODE_WARP
                    || !scooper.pos.iter().chain(craft.pos.iter()).all(|value| value.is_finite())
                    || !scooper.radius.is_finite() || !craft.radius.is_finite() { return None; }
                let distance = crate::space::dist(scooper.pos, craft.pos) - f64::from(scooper.radius) - f64::from(craft.radius);
                if !distance.is_finite() || distance > infinity_core::consts::fighters::FIGHTER_SCOOP_RANGE { return None; }
                if control.controller.is_some() || control.controller_owner.is_some() { return None; }
                let (squadron, _, membership) = actor.installed_squadron(squadron_id)?;
                let installation = squadron.installation()?;
                let identity = squadron.identity()?;
                if membership != control.membership || squadron.live() == 0
                    || !crate::space::fighters::contact_free(actor, squadron_id)
                    || actor.combat_phase(squadron_id) != Some(crate::space::combat::CombatPhase::Live)
                    || identity.item != squadron_id || identity.system != *system || identity.owner != item.owner_id
                    || identity.type_id != item.type_id || !item.singleton || !identity.singleton
                    || identity.controller_ship.is_some() || identity.controller_character.is_some() || identity.tube_flag.is_some() {
                    return None;
                }
                let ball = actor.capture_ball(squadron_id)?;
                Some((membership, installation, identity, ball))
            }
        }
    }
}

/// Economy, physical-ship and condition guards held across one custody write.
/// Release in reverse acquisition order with the existing return ownership.
pub(super) struct CustodyGuards {
    pub(super) gate: Option<tokio::sync::OwnedMutexGuard<()>>,
    pub(super) ships: Option<crate::space::ship_locks::ShipGuards>,
    pub(super) market: Option<infinity_economy::market::economy_lock::Guard>,
}

impl Drop for CustodyGuards {
    fn drop(&mut self) {
        drop(self.gate.take());
        drop(self.ships.take());
        drop(self.market.take());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CustodyDisposition { Abandoned, Scooped, ReleasedToLive }

/// Evidence that this exact actor capture was applied or released.
pub(super) struct CustodyReceipt {
    pub(super) ball: crate::space::system::observers::BallToken,
    pub(super) installation: u64,
    pub(super) membership: u64,
    pub(super) token: u64,
    pub(super) disposition: CustodyDisposition,
}

/// The actor capture one custody operation commits or releases.
pub(super) struct CustodyCapture {
    pub(super) system: i64,
    pub(super) squadron: i64,
    pub(super) kind: CustodyKind,
    pub(super) membership: u64,
    pub(super) token: u64,
    pub(super) ball: crate::space::system::observers::BallToken,
    pub(super) installation: u64,
    pub(super) baseline: Arc<InstallIdentity>,
    pub(super) transition: crate::space::system::boarding::CombatTransition,
    pub(super) guards: Option<CustodyGuards>,
    pub(super) written: Option<CustodyWritten>,
    pub(super) receipt: Option<CustodyReceipt>,
}

/// What the committed abandon transaction actually wrote.
pub(super) struct AbandonWritten {
    locked: inventory::LockedRoster,
    source_tube: Tube,
    bound: fighters::Squadron,
    tube: Tube,
    checkpoint: Arc<crate::space::combat::squadron::CommittedCheckpoint>,
    resources: Vec<infinity_storage::dao::fighters::abilities::MemberAbility>,
    source_revision: u64,
    source_saved_revision: u64,
    notices: Option<Outbox>,
}

/// What the committed scoop transaction actually wrote.
pub(super) struct ScoopWritten {
    locked: inventory::LockedRoster,
    bound: fighters::Squadron,
    moved: infinity_storage::dao::items::loading::Item,
    checkpoint: Arc<crate::space::combat::squadron::CommittedCheckpoint>,
    resources: Vec<infinity_storage::dao::fighters::abilities::MemberAbility>,
    source_revision: u64,
    source_saved_revision: u64,
    notices: Option<Outbox>,
}

impl AbandonWritten {
    fn matches(&self, capture: &CustodyCapture) -> bool {
        let Some((ship, owner, tube)) = (match &capture.kind {
            CustodyKind::Abandon { ship, owner, tube, .. } => Some((*ship, *owner, *tube)),
            _ => None,
        }) else { return false };
        let locked = &self.locked;
        self.bound.item_id == capture.squadron && locked.squadron.item_id == capture.squadron
            && locked.item.location_id == capture.system && locked.item.flag_id == 0 && locked.item.singleton
            && locked.item.owner_id == owner
            && self.bound.state == INSPACE
            && self.bound.controller_ship_id.is_none() && self.bound.controller_character_id.is_none()
            && self.bound.roster_generation == capture.baseline.roster_generation
            && locked.squadron.control_epoch.checked_add(1) == Some(self.bound.control_epoch)
            && locked.squadron.revision.checked_add(1) == Some(self.bound.revision)
            && self.source_tube.controller_ship_id == ship && self.source_tube.tube_flag == tube
            && self.source_tube.squadron_id == Some(capture.squadron)
            && self.tube.controller_ship_id == ship && self.tube.tube_flag == tube
            && self.tube.squadron_id.is_none() && self.tube.task.is_none()
            && self.tube.phase == EMPTY && self.tube.started_at.is_none() && self.tube.deadline.is_none()
            && self.source_tube.generation.checked_add(1) == Some(self.tube.generation)
            && self.source_tube.revision.checked_add(1) == Some(self.tube.revision)
            && (self.source_revision == self.source_saved_revision || self.checkpoint.saved(capture.squadron))
            && self.resources.len() == locked.states.len()
    }
}

impl ScoopWritten {
    fn matches(&self, capture: &CustodyCapture) -> bool {
        let Some((owner, ship, flag)) = (match &capture.kind {
            CustodyKind::Scoop { owner, ship, flag, .. } => Some((*owner, *ship, *flag)),
            _ => None,
        }) else { return false };
        let locked = &self.locked;
        self.bound.item_id == capture.squadron && locked.squadron.item_id == capture.squadron
            && self.bound.state == EMPTY
            && self.bound.controller_ship_id.is_none() && self.bound.controller_character_id.is_none()
            && self.bound.roster_generation == capture.baseline.roster_generation
            && locked.squadron.revision.checked_add(1) == Some(self.bound.revision)
            && self.moved.item_id == capture.squadron && self.moved.location_id == ship
            && self.moved.flag_id == flag && self.moved.owner_id == owner
            && self.moved.type_id == locked.item.type_id && self.moved.quantity == locked.item.quantity
            && self.moved.singleton && self.moved.location_id > 0
            && (self.source_revision == self.source_saved_revision || self.checkpoint.saved(capture.squadron))
            && self.resources.len() == locked.states.len()
    }
}

/// The complete written custody prefix retained for the Seal and publication.
pub(super) enum CustodyWritten {
    Abandon(AbandonWritten),
    Scoop(ScoopWritten),
}

impl CustodyWritten {
    pub(super) fn matches(&self, capture: &CustodyCapture) -> bool {
        match self { Self::Abandon(written) => written.matches(capture), Self::Scoop(written) => written.matches(capture) }
    }
    pub(super) fn has_notices(&self) -> bool {
        match self { Self::Abandon(written) => written.notices.is_some(), Self::Scoop(written) => written.notices.is_some() }
    }
    pub(super) fn take_notices(&mut self) -> Option<Outbox> {
        match self { Self::Abandon(written) => written.notices.take(), Self::Scoop(written) => written.notices.take() }
    }
    pub(super) fn checkpoint(&self) -> &Arc<crate::space::combat::squadron::CommittedCheckpoint> {
        match self { Self::Abandon(written) => &written.checkpoint, Self::Scoop(written) => &written.checkpoint }
    }

    /// The `(control_epoch, revision)` the committed bind produced, for the
    /// actor-side rebind. Scoop removes its record instead, so only Abandon
    /// carries one.
    pub(super) fn detached(&self) -> Option<(i64, i64)> {
        match self { Self::Abandon(written) => Some((written.bound.control_epoch, written.bound.revision)), Self::Scoop(_) => None }
    }
}

/// Abandon one currently controlled in-space squadron.
pub(crate) async fn abandon(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>, fighter: i64) -> Result<(), CallError> {
    if fighter <= 0 { return Err(refuse()); }
    let carrier = admission::carrier(db, sde, identity).await?;
    let owner = world.shared().ok_or_else(refuse)?;
    let answer = owner.fighters().submit(owner.clone(), carrier.ship, owned::Request::Abandon { identity: *identity, fighter })?.await.map_err(|_| refuse())??;
    match answer { owned::Answer::Custody => Ok(()), _ => Err(refuse()) }
}

/// Scoop one physically abandoned squadron into a legal hold of the selected hull.
pub(crate) async fn scoop(identity: &Identity, db: &Db, world: &World, sde: &Arc<Sde>, fighter: i64, flag: i64) -> Result<(), CallError> {
    if fighter <= 0 { return Err(refuse()); }
    let flag = i32::try_from(flag).map_err(|_| refuse())?;
    if !matches!(flag, FLAG_CARGO | FLAG_FLEET_HANGAR | FLAG_FIGHTER_BAY) { return Err(refuse()); }
    let hull = admission::selected_hull(db, sde, identity).await?;
    let owner = world.shared().ok_or_else(refuse)?;
    let answer = owner.fighters().submit(owner.clone(), hull.ship, owned::Request::Scoop { identity: *identity, fighter, flag: i64::from(flag) })?.await.map_err(|_| refuse())??;
    match answer { owned::Answer::Custody => Ok(()), _ => Err(refuse()) }
}

/// Durable and type checks for one Abandon before the actor capture.
pub(super) async fn admit_abandon(db: &Db, sde: &Arc<Sde>, identity: &Identity, fighter: i64) -> Result<CustodyKind, CallError> {
    let carrier = admission::carrier(db, sde, identity).await?;
    let item = load_items(db, sde, ItemQuery::Id(fighter)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if item.owner_id != carrier.owner || item.location_id != carrier.system || item.flag_id != 0 || !item.singleton
        || item.category_id != i64::from(CATEGORY_FIGHTER) || item.quantity <= 0 { return Err(refuse()); }
    let record = fighters::read(db, fighter).await.map_err(db_err)?.ok_or_else(refuse)?;
    if record.controller_ship_id != Some(carrier.ship) || record.controller_character_id != Some(identity.char_id)
        || record.state != INSPACE { return Err(refuse()); }
    let row = fighters::tubes::list(db, carrier.ship).await.map_err(db_err)?
        .into_iter().find(|row| row.squadron_id == Some(fighter)).ok_or_else(refuse)?;
    if row.phase != INSPACE || row.task.is_some() { return Err(refuse()); }
    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?
        .fighters().ok_or_else(refuse)?.clone();
    if !definitions.carrier.iter().any(|spec| spec.type_id == item.type_id) { return Err(refuse()); }
    Ok(CustodyKind::Abandon { ship: carrier.ship, owner: carrier.owner, tube: row.tube_flag, system: carrier.system, item, record })
}

/// Durable and hold checks for one Scoop before the actor capture.
pub(super) async fn admit_scoop(db: &Db, sde: &Arc<Sde>, identity: &Identity, fighter: i64, flag: i32) -> Result<CustodyKind, CallError> {
    let hull = admission::selected_hull(db, sde, identity).await?;
    if !matches!(flag, FLAG_CARGO | FLAG_FLEET_HANGAR | FLAG_FIGHTER_BAY) { return Err(refuse()); }
    let item = load_items(db, sde, ItemQuery::Id(fighter)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if item.location_id != hull.system || item.flag_id != 0 || !item.singleton
        || item.category_id != i64::from(CATEGORY_FIGHTER) || item.quantity <= 0 { return Err(refuse()); }
    if !crate::services::inventory::holds::accepts(sde, flag, item.type_id) { return Err(refuse()); }
    let record = fighters::read(db, fighter).await.map_err(db_err)?.ok_or_else(refuse)?;
    if record.state != INSPACE || record.controller_ship_id.is_some() || record.controller_character_id.is_some() { return Err(refuse()); }
    if infinity_storage::dao::items::fighters::tube_count(db, fighter).await.map_err(db_err)? != 0 { return Err(refuse()); }
    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?
        .fighters().ok_or_else(refuse)?.clone();
    if !definitions.carrier.iter().any(|spec| spec.type_id == item.type_id) { return Err(refuse()); }
    Ok(CustodyKind::Scoop { owner: hull.owner, ship: hull.ship, flag, system: hull.system, item })
}

/// The locked in-space write set one custody transaction revalidates.
pub(super) struct LockedSquadron {
    pub(super) roster: inventory::LockedRoster,
    pub(super) binding: infinity_storage::dao::items::fighters::Binding,
}

/// Lock the squadron item, then the squadron, binding, member and slot rows.
async fn lock_in_space(tx: &Transaction<'_>, squadron: i64) -> Result<LockedSquadron, CallError> {
    let item = infinity_storage::dao::items::fighters::lock_item(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    let binding = infinity_storage::dao::items::fighters::lock_binding(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    let record = fighters::read(tx, squadron).await.map_err(db_err)?.ok_or_else(refuse)?;
    let members = fighters::members::lock_roster(tx, squadron, record.roster_generation).await.map_err(db_err)?;
    let fences = fighters::abilities::lock_fences(tx, squadron).await.map_err(db_err)?;
    let states = fighters::abilities::member_states(tx, squadron, record.roster_generation).await.map_err(db_err)?;
    Ok(LockedSquadron { roster: inventory::LockedRoster { item, squadron: record, members, fences, states }, binding })
}

/// Execute all abandon writes in the caller's transaction: lock the squadron,
/// member and tube set, checkpoint the live survivor resources, terminate
/// control and free the original tube. The physical item and quantity stay.
pub(super) async fn write_abandon_in<E: Send>(
    tx: &Transaction<'_>, kind: &CustodyKind, baseline: &InstallIdentity,
    snapshot: &crate::space::combat::ActorConditionSnapshot, facts: Option<&crate::space::snapshot::FactCheckpoint>,
    managed: &mut Outbox<E>, notices: Outbox,
) -> Result<CustodyWritten, CallError> {
    let CustodyKind::Abandon { ship, owner, tube, system, .. } = kind else { return Err(refuse()) };
    let LockedSquadron { roster: locked, binding } = lock_in_space(tx, baseline.item).await?;
    if binding.controller_ship_id != Some(*ship) || binding.controller_character_id != Some(*owner)
        || binding.tube_flag != Some(*tube)
        || locked.item.location_id != *system || locked.item.flag_id != 0 || !locked.item.singleton
        || locked.item.owner_id != *owner || locked.item.quantity <= 0
        || locked.squadron.state != INSPACE
        || locked.squadron.controller_ship_id != Some(*ship) || locked.squadron.controller_character_id != Some(*owner)
        || locked.squadron.roster_generation != baseline.roster_generation
        || locked.squadron.control_epoch != baseline.control_epoch {
        return Err(refuse());
    }
    let definitions = crate::lua::retained_content(&baseline.content_namespace, &baseline.content_version)?
        .fighters().ok_or_else(refuse)?.clone();
    let spec = definitions.carrier.iter().find(|spec| spec.type_id == locked.item.type_id).ok_or_else(refuse)?;
    let returning::CohortProof::Verified(_) = returning::prove_cohort(tx, baseline, Some(snapshot), &locked.members, locked.item.quantity).await.map_err(db_err)? else {
        return Err(refuse());
    };
    let checkpoint = Arc::new(crate::space::system::boarding::transitions::checkpoint(
        tx, managed, *system, std::slice::from_ref(snapshot), facts,
    ).await?);
    let resources = returning::checkpoint_resources(&checkpoint, &locked, snapshot, spec)?;
    let epoch = locked.squadron.control_epoch.checked_add(1).ok_or_else(refuse)?;
    let bound = fighters::bind(tx, baseline.item, locked.squadron.revision, None, None, epoch, INSPACE)
        .await.map_err(db_err)?.ok_or_else(refuse)?;
    let source_tube = fighters::tubes::list(tx, *ship).await.map_err(db_err)?
        .into_iter().find(|row| row.tube_flag == *tube && row.squadron_id == Some(baseline.item)).ok_or_else(refuse)?;
    let generation = source_tube.generation.checked_add(1).ok_or_else(refuse)?;
    let next = Tube {
        controller_ship_id: *ship, tube_flag: *tube, squadron_id: None, class: source_tube.class.clone(),
        task: None, phase: EMPTY.into(), generation, started_at: None, deadline: None, revision: source_tube.revision,
    };
    let tube_row = fighters::tubes::advance(tx, &next).await.map_err(db_err)?.ok_or_else(refuse)?;
    Ok(CustodyWritten::Abandon(AbandonWritten {
        locked, source_tube, bound, tube: tube_row, checkpoint, resources,
        source_revision: snapshot.revision, source_saved_revision: snapshot.saved_revision,
        notices: Some(notices),
    }))
}

/// Execute all scoop writes in the caller's transaction: lock the squadron,
/// member and slot set, checkpoint the live survivor resources, verify the
/// destination hold and move the whole roster into it. Member provenance,
/// charges and cooldowns move with the item; no stack merge happens.
pub(super) async fn write_scoop_in<E: Send>(
    tx: &Transaction<'_>, kind: &CustodyKind, baseline: &InstallIdentity,
    snapshot: &crate::space::combat::ActorConditionSnapshot, facts: Option<&crate::space::snapshot::FactCheckpoint>,
    sde: &Arc<Sde>, managed: &mut Outbox<E>, mut notices: Outbox,
) -> Result<CustodyWritten, CallError> {
    let CustodyKind::Scoop { owner, ship, flag, system, .. } = kind else { return Err(refuse()) };
    let LockedSquadron { roster: locked, binding } = lock_in_space(tx, baseline.item).await?;
    if binding.controller_ship_id.is_some() || binding.controller_character_id.is_some() || binding.tube_flag.is_some()
        || locked.item.location_id != *system || locked.item.flag_id != 0 || !locked.item.singleton
        || locked.item.quantity <= 0
        || locked.squadron.state != INSPACE
        || locked.squadron.controller_ship_id.is_some() || locked.squadron.controller_character_id.is_some()
        || locked.squadron.roster_generation != baseline.roster_generation
        || locked.squadron.control_epoch != baseline.control_epoch {
        return Err(refuse());
    }
    let definitions = crate::lua::retained_content(&baseline.content_namespace, &baseline.content_version)?
        .fighters().ok_or_else(refuse)?.clone();
    let spec = definitions.carrier.iter().find(|spec| spec.type_id == locked.item.type_id).ok_or_else(refuse)?;
    let returning::CohortProof::Verified(_) = returning::prove_cohort(tx, baseline, Some(snapshot), &locked.members, locked.item.quantity).await.map_err(db_err)? else {
        return Err(refuse());
    };
    let checkpoint = Arc::new(crate::space::system::boarding::transitions::checkpoint(
        tx, managed, *system, std::slice::from_ref(snapshot), facts,
    ).await?);
    let resources = returning::checkpoint_resources(&checkpoint, &locked, snapshot, spec)?;
    let additions = [crate::services::inventory::hold_storage::Addition {
        type_id: locked.item.type_id, singleton: true, quantity: locked.item.quantity,
    }];
    if crate::services::inventory::hold_storage::check_destination(
        tx, sde, *owner, *ship, *flag, &additions, Default::default(), crate::services::inventory::hold_storage::CapacitySource::Current,
    ).await?.is_none() {
        return Err(refuse());
    }
    let item = load_items(tx, sde, ItemQuery::Id(baseline.item)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if item.location_id != *system || item.flag_id != 0 || !item.singleton
        || item.type_id != locked.item.type_id || item.owner_id != locked.item.owner_id
        || item.quantity != locked.item.quantity {
        return Err(refuse());
    }
    if !infinity_storage::dao::items::inventory::move_item(tx, &item, *ship, *flag, *owner, true).await.map_err(db_err)? {
        return Err(refuse());
    }
    let moved = load_items(tx, sde, ItemQuery::Id(baseline.item)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
    if moved.location_id != *ship || moved.flag_id != *flag || moved.owner_id != *owner
        || moved.type_id != item.type_id || moved.quantity != item.quantity || !moved.singleton {
        return Err(refuse());
    }
    infinity_service::items::notify_owner_item_change(&mut notices, &moved, *owner, [
        (infinity_core::consts::IX_LOCATION_ID, marshal::Value::Int(item.location_id)),
        (infinity_core::consts::IX_FLAG, marshal::Value::Int(i64::from(item.flag_id))),
        (infinity_core::consts::IX_OWNER_ID, marshal::Value::Int(item.owner_id)),
    ]);
    let epoch = locked.squadron.control_epoch.checked_add(1).ok_or_else(refuse)?;
    let bound = fighters::bind(tx, baseline.item, locked.squadron.revision, None, None, epoch, EMPTY)
        .await.map_err(db_err)?.ok_or_else(refuse)?;
    Ok(CustodyWritten::Scoop(ScoopWritten {
        locked, bound, moved, checkpoint, resources,
        source_revision: snapshot.revision, source_saved_revision: snapshot.saved_revision,
        notices: Some(notices),
    }))
}
