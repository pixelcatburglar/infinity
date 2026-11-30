//! One prepared fighter entry for a due launch and a cold system restore.
//! The retained roster is the only resource authority. A missing slot is a
//! refusal, never a full or empty fallback, and the child actor does not
//! become a second owner of the carrier's loaded modules.
use std::sync::Arc;
use infinity_storage::dao::fighters;
use infinity_storage::dao::items::fighters::{self as items, Positioned};
use infinity_storage::Executor;
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use crate::space::combat::squadron::{Entry, Member, Squadron};
use crate::space::{Ball, System};
use super::inventory::{self, ColdRoster};

fn refuse() -> CallError { notify_error(infinity_core::messages::fighters::UNAVAILABLE) }

/// The persistent ball, typed health and child fit one installer consumes. `law: None` means the payload is not prepared before COMMIT; the post-commit or cold fence fills it, and the installer refuses `None`.
pub(crate) struct Prepared { pub ball: Ball, pub core: crate::space::fighters::PreparedSquadron, pub identity: std::sync::Arc<crate::space::combat::squadron::InstallIdentity>, pub control: crate::space::fighters::ControlIntent, pub system: i64, pub law: Option<crate::space::combat::law::LawInputs> }

/// Convert one validated cold roster into the actor entry. Member identity, shield fraction and slot tuples stay exact.
pub(super) fn entry(roster: &ColdRoster, item: &items::LockedItem, tube: Option<&fighters::tubes::Tube>, spec: &crate::lua::content::fighters::FighterType, capacity: f64, resonance: [f64; 4]) -> Result<(Squadron, std::sync::Arc<crate::space::combat::squadron::InstallIdentity>), CallError> {
    if !capacity.is_finite() || capacity <= 0.0 || resonance.iter().any(|value| !value.is_finite() || *value < 0.0) { return Err(refuse()); }
    let mut fences = [None; 3];
    for fence in &roster.fences {
        let index = usize::try_from(fence.slot).map_err(|_| refuse())?;
        if fences.get(index).is_none_or(|slot| slot.is_some()) { return Err(refuse()); }
        fences[index] = Some((fence.incarnation, fence.revision));
    }
    let members = roster.members.iter().map(|(member, slots)| Ok(Member {
        ordinal: u8::try_from(member.ordinal).ok().filter(|ordinal| *ordinal < 12).ok_or_else(refuse)?, roster_generation: member.roster_generation,
        incarnation: member.member_incarnation, checkpoint_revision: member.checkpoint_revision, shield: (member.shield * capacity).clamp(0.0, capacity), capacity, resonance, slots: *slots,
    })).collect::<Result<Vec<_>, CallError>>()?;
    let mut members_identity = [None; crate::space::fighters::resources::MAX_MEMBERS];
    for member in &members { if let Some(slot) = members_identity.get_mut(member.ordinal as usize) { *slot = Some(crate::space::combat::squadron::MemberIdentity { roster_generation: member.roster_generation, ordinal: member.ordinal, incarnation: member.incarnation }); } }
    if item.owner_id <= 0 || item.location_id <= 0 || item.type_id <= 0 || !item.singleton || item.quantity != members.len() as i64
        || match tube {
            Some(tube) => tube.squadron_id != Some(roster.squadron.item_id)
                || Some(tube.controller_ship_id) != roster.squadron.controller_ship_id
                || crate::space::fighters::tubes::tube_slot(tube.tube_flag).is_none(),
            None => roster.squadron.controller_ship_id.is_some() || roster.squadron.controller_character_id.is_some(),
        } { return Err(refuse()); }
    let identity = std::sync::Arc::new(crate::space::combat::squadron::InstallIdentity { item: roster.squadron.item_id, type_id: item.type_id, owner: item.owner_id, system: item.location_id, singleton: item.singleton, original_quantity: item.quantity, content_namespace: roster.squadron.content_namespace.clone(), content_version: roster.squadron.content_version.clone(), controller_ship: roster.squadron.controller_ship_id, controller_character: roster.squadron.controller_character_id, tube_flag: tube.map(|tube| tube.tube_flag), control_epoch: roster.squadron.control_epoch, roster_generation: roster.squadron.roster_generation, members: members_identity });
    let squadron = Squadron::new(Entry { control_epoch: roster.squadron.control_epoch, squadron_revision: roster.squadron.revision, roster_generation: roster.squadron.roster_generation, fences, slots: spec.slots.clone(), source: crate::space::combat::squadron::EntrySource::Persisted(identity.clone()) }, members).ok_or_else(refuse)?;
    Ok((squadron, identity))
}


/// Restore one persisted in-space squadron into the loading system actor.
/// A still-controlled squadron revalidates its carrier tube and parent fit; a
/// committed detached squadron restores its physical object with the item
/// owner's own skills, no controller, no tube and no inherited carrier fit.
pub(crate) async fn restore_in_system(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, system_id: i64, row: Positioned, system: &mut System) -> Result<Option<Prepared>, CallError> {
    if sde.types.get(row.type_id).and_then(|kind| kind.category_id) != Some(infinity_core::consts::CATEGORY_FIGHTER) { return Ok(None); }
    let Some(record) = fighters::read(ex, row.item_id).await.map_err(db_err)? else { return Ok(None); };
    if record.state != crate::space::fighters::tubes::INSPACE { return Ok(None); }
    let item = items::LockedItem { quantity: row.quantity, owner_id: row.owner_id, type_id: row.type_id, location_id: system_id, flag_id: 0, singleton: row.singleton };
    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?.fighters().ok_or_else(refuse)?.clone();
    let spec = definitions.carrier.iter().find(|spec| spec.type_id == row.type_id).ok_or_else(refuse)?;
    let roster = inventory::prepare(ex, &item, record.clone(), spec).await?;
    let child_projections = system.projections_on(row.item_id);
    let (tube, affiliation, ship_projections, sources) = match (record.controller_ship_id, record.controller_character_id) {
        (Some(parent), Some(owner)) => {
            let tubes = fighters::tubes::list(ex, parent).await.map_err(db_err)?;
            let mut matches = tubes.iter().filter(|tube| tube.squadron_id == Some(row.item_id) && tube.phase == crate::space::fighters::tubes::INSPACE);
            let tube = matches.next().ok_or_else(refuse)?.clone();
            if matches.next().is_some() { return Err(refuse()); }
            let ship_projections = system.projections_on(parent);
            let mut sources = system.runtime_sources_anchored(parent, Some(owner));
            sources.extend(system.runtime_sources_anchored(row.item_id, None));
            let corporation = infinity_storage::dao::characters::crimewatch::corporation(ex, owner).await.map_err(db_err)?.ok_or_else(refuse)?;
            (Some(tube), (corporation, -1), ship_projections, sources)
        }
        (None, None) => {
            if items::tube_count(ex, row.item_id).await.map_err(db_err)? != 0 { return Err(refuse()); }
            (None, (infinity_core::consts::OWNER_UNOWNED, -1), Vec::new(), Vec::new())
        }
        _ => return Err(refuse()),
    };
    prepare_roster(ex, sde, &roster, &item, tube.as_ref(), row.pos, affiliation, crate::space::fighters::ControlIntent::Dormant, ship_projections, child_projections, sources).await.map(Some)
}
/// Build the child fit and ball from one captured roster. A still-controlled
/// squadron inherits its carrier's inputs; a detached squadron keeps the item
/// owner's own skills without reviving the old hull's fit or runtime sources.
pub(super) async fn prepare_roster(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, roster: &ColdRoster, item: &items::LockedItem, tube: Option<&fighters::tubes::Tube>, pos: [f64; 3], affiliation: (i64, i64), control: crate::space::fighters::ControlIntent, ship_projections: Vec<crate::services::effects::projection::Projection>, child_projections: Vec<crate::services::effects::projection::Projection>, runtime_sources: Vec<infinity_dogma::runtime::RuntimeModifierSource>) -> Result<Prepared, CallError> {
    if !pos.iter().all(|value| value.is_finite()) || item.quantity != roster.members.len() as i64 { return Err(refuse()); }
    let record = &roster.squadron;
    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?.fighters().ok_or_else(refuse)?.clone();
    let spec = definitions.carrier.iter().find(|spec| spec.type_id == item.type_id).ok_or_else(refuse)?;
    let (fit, key) = match (record.controller_ship_id, record.controller_character_id) {
        (Some(controller), Some(owner)) => crate::services::fit::fighters::load_owned_child(ex, sde.clone(), owner, controller, record.item_id, ship_projections, child_projections, runtime_sources).await?,
        (None, None) => crate::services::fit::fighters::load_detached_child(ex, sde.clone(), item.owner_id, record.item_id, child_projections).await?,
        _ => return Err(refuse()),
    };
    let fitted = crate::space::fighters::FittedSquadron::new(fit, key).map_err(|_| refuse())?;
    let (capacity, resonance) = fitted.defense();
    let (squadron, identity) = entry(roster, item, tube, spec, capacity, resonance)?;
    let ball = crate::services::space_balls::owned_child(&fitted.fit().dogma, fitted.key(), record.item_id, item.type_id, item.owner_id, affiliation, pos, squadron.wire_fractions())?;
    Ok(Prepared { ball, core: fitted.prepare(squadron), identity, control, system: item.location_id, law: None })
}



/// Publish one committed in-space task through the loaded system actor. The lane stays owned until this returns. A launch holds `LawCold` across the actor installation await.
pub(super) async fn publish(world: &Arc<crate::space::World>, live: &Arc<super::owned::Live>, abort: bool) -> Result<(), CallError> {
    let system = if abort { live.abort_system() } else { live.completion_system() }.ok_or_else(refuse)?;
    let mut cold = None;
    if !abort && live.launch_publication() {
        let held = crate::services::crimewatch::law::LawCold::acquire(world).await;
        let (owner, type_id) = live.prepared_identity().ok_or_else(refuse)?;
        let law = crate::services::ship::balls::law_inputs(world, owner, type_id, &held).await?;
        if !live.attach_law(law) { return Err(refuse()); }
        cold = Some(held);
    }
    let returning = live.returning_publication();
    let custody = live.custody_publication();
    let turn = Arc::clone(live);
    let published = world.with(system, move |actor| {
        if abort {
            if turn.return_abort_system().is_some() { turn.abort_return_in_actor(actor) }
            else if turn.custody_abort_system().is_some() { turn.abort_custody_in_actor(actor) }
            else { turn.abort_start_in_actor(actor) }
        } else if returning { if turn.terminal_return() { turn.publish_terminal_return_in_actor(actor) } else { turn.publish_return_in_actor(actor) } }
        else if custody { turn.publish_custody_in_actor(actor) }
        else { turn.install_in_actor(actor) }
    }).await;
    drop(cold);
    match published { Some(Ok(())) => Ok(()), _ => Err(refuse()) }
}

/// The loss caller has witnessed COMMIT (or proved its original receipt).
/// Read each installed child's actual detached binding once before retirement.
pub(crate) async fn retire_controller(
    db: &crate::db::Db, world: &crate::space::World, system: i64, parent: i64, token: u64, generation: u64,
) -> Result<(), CallError> {
    let mut children = world.with(system, move |actor| {
        if actor.combat_phase(parent) != Some(crate::space::combat::CombatPhase::Dying { token })
            || actor.combat_membership_generation(parent) != Some(generation) { return Vec::new(); }
        actor.balls().filter_map(|ball| {
            let (squadron, _, membership) = actor.installed_squadron(ball.id)?;
            let identity = squadron.identity()?;
            (identity.controller_ship == Some(parent)).then_some((identity, membership))
        }).collect::<Vec<_>>()
    }).await.ok_or_else(refuse)?;
    if children.is_empty() { return Ok(()); }
    children.sort_unstable_by_key(|(identity, _)| identity.item);
    let detached = db.transaction(|tx, _: &mut ()| {
        let children = children.clone();
        Box::pin(async move {
            let mut detached = Vec::with_capacity(children.len());
            for (identity, membership) in children {
                let item = items::lock_item(tx, identity.item).await.map_err(db_err)?.ok_or_else(refuse)?;
                let binding = items::lock_binding(tx, identity.item).await.map_err(db_err)?.ok_or_else(refuse)?;
                let row = fighters::read(tx, identity.item).await.map_err(db_err)?.ok_or_else(refuse)?;
                if row.controller_ship_id.is_some() || row.controller_character_id.is_some()
                    || binding.tube_flag.is_some() || item.owner_id != identity.owner || item.location_id != system || item.flag_id != 0
                    || row.state != crate::space::fighters::tubes::INSPACE || row.roster_generation != identity.roster_generation
                    || row.content_namespace != identity.content_namespace || row.content_version != identity.content_version
                    || items::tube_count(tx, identity.item).await.map_err(db_err)? != 0 { return Err(refuse()); }
                detached.push((identity, membership, row.control_epoch, row.revision));
            }
            Ok(detached)
        })
    }, |detached, ()| async move { Ok::<_, CallError>(detached) }).await?;
    world.with(system, move |actor| crate::space::fighters::apply_controller_loss(
        actor, parent, token, generation, &detached)).await.filter(|done| *done).ok_or_else(refuse)?;
    Ok(())
}
