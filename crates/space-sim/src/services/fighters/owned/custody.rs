//! Retained no-contact custody capture for the Abandon and Scoop operations.
//! The capture freezes the exact in-space squadron inside one actor turn, lets
//! pending member losses drain through the same pending-combat wake, then the
//! write, Seal, commit, publication and abort classification follow the
//! existing return paths. No contact claim and no durable task exist here.

use super::*;
use super::super::custody::{self, CustodyCapture, CustodyGuards, CustodyDisposition, CustodyKind, CustodyReceipt};

#[derive(Clone, Copy)]
struct CustodyAbortView {
    system: i64,
    ship: i64,
    ball: crate::space::system::observers::BallToken,
    installation: u64,
    membership: u64,
    token: u64,
    released: bool,
}

fn custody_abort_view(input: &Input) -> Option<CustodyAbortView> {
    let Input::Custody { capture: Some(capture) } = input else { return None };
    let released = capture.receipt.as_ref().is_some_and(|receipt| receipt.disposition == CustodyDisposition::ReleasedToLive
        && receipt.ball == capture.ball && receipt.installation == capture.installation
        && receipt.membership == capture.membership && receipt.token == capture.token);
    Some(CustodyAbortView {
        system: capture.system, ship: capture.squadron, ball: capture.ball,
        installation: capture.installation, membership: capture.membership, token: capture.token, released,
    })
}

fn store_custody_abort_receipt(input: &mut Input, view: CustodyAbortView) -> bool {
    let Input::Custody { capture: Some(capture) } = input else { return false };
    if capture.system != view.system || capture.squadron != view.ship || capture.ball != view.ball
        || capture.installation != view.installation || capture.membership != view.membership
        || capture.token != view.token || capture.receipt.is_some() {
        return false;
    }
    capture.receipt = Some(CustodyReceipt {
        ball: view.ball, installation: view.installation, membership: view.membership,
        token: view.token, disposition: CustodyDisposition::ReleasedToLive,
    });
    capture.transition.disarm();
    true
}

impl Live {
    /// The retained custody capture for this exact squadron, if one exists.
    pub(super) fn has_custody_capture(&self, fighter: i64) -> bool {
        matches!(infinity_core::poison::lock_or_exit(self.input.lock()).as_ref(),
            Some(Input::Custody { capture: Some(capture), .. }) if capture.squadron == fighter)
    }

    /// Atomically admit the original actor capture into this attempt. A refusal
    /// hands it back so the caller disarms it in the same actor turn.
    pub(super) fn retain_custody(&self, fighter: i64, capture: CustodyCapture) -> Result<(), CustodyCapture> {
        if !matches!(capture.transition.entries.as_slice(), [(token, snapshot)]
            if *token == capture.token && snapshot.item_id == fighter && snapshot.generation == capture.membership) {
            return Err(capture);
        }
        let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
        let xid = infinity_core::poison::lock_or_exit(self.xid.lock());
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        let accepted = match input.as_mut() {
            Some(Input::Custody { capture: slot, .. }) if slot.is_none() && xid.is_none() && seal.is_none() => {
                *slot = Some(capture);
                return Ok(());
            }
            _ => capture,
        };
        drop(seal);
        drop(xid);
        drop(input);
        Err(accepted)
    }

    fn custody_abort_view(&self) -> Option<(bool, CustodyAbortView)> {
        let view = {
            let input = infinity_core::poison::lock_or_exit(self.input.lock());
            input.as_ref().and_then(custody_abort_view)
        };
        if let Some(view) = view { return Some((false, view)); }
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        seal.as_ref().filter(|seal| !seal.committed).and_then(|seal| custody_abort_view(&seal._input)).map(|view| (true, view))
    }

    pub(in crate::services::fighters) fn custody_abort_system(&self) -> Option<i64> {
        self.custody_abort_view().map(|(_, view)| view.system)
    }

    pub(in crate::services::fighters) fn has_custody_abort_receipt(&self) -> bool {
        self.custody_abort_view().is_some_and(|(_, view)| view.released)
    }

    /// Whether the committed Seal carries a custody capture needing actor publication.
    pub(in crate::services::fighters) fn custody_publication(&self) -> bool {
        infinity_core::poison::lock_or_exit(self.seal.lock()).as_ref()
            .is_some_and(|seal| matches!(&seal._input, Input::Custody { capture: Some(_), .. }))
    }

    /// Whether the committed publication already applied its actor disposition.
    pub(in crate::services::fighters) fn has_custody_receipt(&self) -> bool {
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        matches!(seal.as_ref(), Some(Seal { committed: true, _input: Input::Custody { capture: Some(capture), .. }, .. })
            if capture.receipt.as_ref().is_some_and(|receipt| matches!(receipt.disposition,
                    CustodyDisposition::Abandoned | CustodyDisposition::Scooped)
                && receipt.ball == capture.ball && receipt.installation == capture.installation
                && receipt.membership == capture.membership && receipt.token == capture.token))
    }

    /// Apply a proven custody commit once to the exact original actor incarnation.
    pub(in crate::services::fighters) fn publish_custody_in_actor(&self, actor: &mut crate::space::System) -> Result<(), CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (ship, ball, installation, membership, token, facts, checkpoint, detached, kind) = {
            let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            let Some(Seal { committed: true, _input: Input::Custody { capture: Some(capture), .. }, .. }) = seal.as_ref() else {
                return Err(refuse());
            };
            if let Some(receipt) = &capture.receipt {
                return if matches!(receipt.disposition, CustodyDisposition::Abandoned | CustodyDisposition::Scooped)
                    && receipt.ball == capture.ball && receipt.installation == capture.installation
                    && receipt.membership == capture.membership && receipt.token == capture.token {
                    Ok(())
                } else {
                    Err(refuse())
                };
            }
            let Some(written) = capture.written.as_ref() else { return Err(refuse()) };
            (capture.squadron, capture.ball, capture.installation, capture.membership, capture.token,
                capture.transition.facts.clone(), std::sync::Arc::clone(written.checkpoint()), written.detached(), capture.kind.clone())
        };
        let installed = actor.installed_squadron(ship).is_some_and(|(squadron, _, generation)|
            generation == membership && squadron.installation() == Some(installation));
        if !actor.ball_token_current(ball) || !installed { return Err(refuse()); }
        if let Some(facts) = &facts { facts.acknowledge(actor, &checkpoint); }
        if matches!(&kind, CustodyKind::Abandon { .. }) && facts.is_none() {
            for save in checkpoint.saves.iter().filter(|save| save.item_id == ship && save.generation == membership) {
                actor.acknowledge_squadron_save(ship, save.generation, save.revision, &save.saved, save.complete);
            }
        }
        let applied = match &kind {
            CustodyKind::Abandon { owner, tube, .. } => {
                let Some((epoch, revision)) = detached else { return Err(refuse()) };
                if !crate::space::fighters::apply_abandon(actor, ship, token, membership, epoch, revision) { return Err(refuse()); }
                actor.notify_pilot(*owner, "OnFighterRemovedFromController",
                    vec![marshal::Value::Int(ship), marshal::Value::Int(i64::from(*tube))]);
                actor.notify_pilot(*owner, "OnFighterTubeTaskStatus",
                    vec![marshal::Value::Int(i64::from(*tube)), marshal::Value::str(crate::space::fighters::tubes::EMPTY),
                        marshal::Value::None, marshal::Value::None, marshal::Value::None]);
                CustodyDisposition::Abandoned
            }
            CustodyKind::Scoop { .. } => {
                if !crate::space::fighters::apply_scoop(actor, ship, token, membership) { return Err(refuse()); }
                CustodyDisposition::Scooped
            }
        };
        let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        let Some(Seal { committed: true, _input: Input::Custody { capture: Some(capture), .. }, .. }) = seal.as_mut() else {
            return Err(refuse());
        };
        if capture.ball != ball || capture.installation != installation || capture.membership != membership
            || capture.token != token || capture.receipt.is_some() {
            return Err(refuse());
        }
        capture.receipt = Some(CustodyReceipt { ball, installation, membership, token, disposition: applied });
        capture.transition.disarm();
        Ok(())
    }

    /// Release the original held capture in the actor turn for a failed attempt.
    /// A still-draining loss queue refuses until the same retry sees it empty.
    pub(in crate::services::fighters) fn abort_custody_in_actor(&self, actor: &mut crate::space::System) -> Result<(), CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (sealed, view) = self.custody_abort_view().ok_or_else(refuse)?;
        if view.released { return Ok(()); }
        let installed = actor.installed_squadron(view.ship).is_some_and(|(squadron, _, generation)|
            generation == view.membership && squadron.installation() == Some(view.installation));
        if !actor.ball_token_current(view.ball) || !installed
            || crate::space::fighters::custody_pending_loss(actor, view.ship, view.token, view.membership) != Some(false) {
            return Err(refuse());
        }
        if !actor.cancel_combat_transition(view.ship, view.token, view.membership) { return Err(refuse()); }
        let recorded = if sealed {
            let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            seal.as_mut().filter(|seal| !seal.committed)
                .is_some_and(|seal| store_custody_abort_receipt(&mut seal._input, view))
        } else {
            let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
            input.as_mut().is_some_and(|input| store_custody_abort_receipt(input, view))
        };
        if recorded { Ok(()) } else { Err(refuse()) }
    }
}

impl Owner {
    /// Freeze the exact in-space squadron and retain its capture before leaving
    /// the actor. The pending mark lets member losses drain; the wake resumes
    /// this same lane when the actor reaches them.
    pub(in crate::services::fighters) async fn capture_custody(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>, kind: CustodyKind,
    ) -> Result<bool, CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let system = kind.system();
        let squadron = kind.squadron();
        let hull = kind.ship();
        let _market = infinity_economy::market::lock().await;
        let _gate = world.lock_condition_snapshot(system).await.map_err(|_| refuse())?;
        let owner = self.clone();
        let live_actor = live.clone();
        world.with(system, move |actor| {
            let mut state = infinity_core::poison::lock_or_exit(owner.state.lock());
            let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| std::sync::Arc::ptr_eq(&lane.live, &live_actor)
                && lane.child_active && matches!(lane.stage, RunStage::Business | RunStage::PendingLoss)) else { return false; };
            let Some((membership, installation, baseline, ball)) = kind.capture(actor) else { return false; };
            let Some(transition) = actor.begin_condition_transitions(&[squadron]) else { return false; };
            let Some((token, snapshot)) = transition.entries.first() else { drop(state); drop(transition); return false; };
            let token = *token;
            if snapshot.generation != membership { drop(state); drop(transition); return false; }
            let weak_owner = Arc::downgrade(&owner);
            let weak_live = Arc::downgrade(&live_actor);
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if let (Some(owner), Some(live)) = (weak_owner.upgrade(), weak_live.upgrade()) {
                    owner.request_resume(hull, &live);
                }
            });
            let callback_wake = wake.clone();
            let callback: Arc<dyn Fn() -> crate::space::NpcFuture + Send + Sync> = Arc::new(move || {
                let wake = callback_wake.clone();
                Box::pin(async move { wake(); })
            });
            if !actor.mark_pending_transition(squadron, token, membership, callback) {
                drop(state);
                drop(transition);
                return false;
            }
            let capture = CustodyCapture {
                system, squadron, kind, membership, token, ball, installation, baseline,
                transition, guards: None, written: None, receipt: None,
            };
            match live_actor.retain_custody(squadron, capture) {
                Ok(()) => {
                    lane.stage = RunStage::PendingLoss;
                    actor.release_pending_combat(squadron, token, membership);
                    true
                }
                Err(capture) => { drop(state); drop(capture); false }
            }
        }).await.ok_or_else(refuse)
    }

    /// Refresh the retained custody transition after its loss dependencies drain.
    pub(in crate::services::fighters) async fn refresh_custody(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>, fighter: i64,
    ) -> Result<ReturnStatus, CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (system, hull) = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Custody { capture: Some(capture), .. }) = input.as_ref() else {
                return Ok(ReturnStatus::Refused);
            };
            if capture.squadron != fighter || capture.guards.is_some() || capture.written.is_some() {
                return Ok(ReturnStatus::Refused);
            }
            (capture.system, capture.kind.ship())
        };
        let market = infinity_economy::market::lock().await;
        let ships = world.lock_ships(&[hull, fighter]).await;
        let gate = world.lock_condition_snapshot(system).await.map_err(|_| refuse())?;
        let guards = CustodyGuards { gate: Some(gate), ships: Some(ships), market: Some(market) };
        let owner = self.clone();
        let live_actor = live.clone();
        let result = world.with(system, move |actor| {
            let mut state = infinity_core::poison::lock_or_exit(owner.state.lock());
            let Some(_lane) = state.lanes.get_mut(&hull).filter(|lane| std::sync::Arc::ptr_eq(&lane.live, &live_actor)
                && lane.child_active && lane.stage == RunStage::PendingLoss) else {
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            };
            let mut input = infinity_core::poison::lock_or_exit(live_actor.input.lock());
            let Some(Input::Custody { capture: Some(capture), .. }) = input.as_mut() else {
                drop(input);
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            };
            if capture.squadron != fighter || capture.system != system || capture.guards.is_some() || capture.written.is_some() {
                drop(input);
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            }
            let current = actor.ball_token_current(capture.ball) && actor.installed_squadron(fighter).is_some_and(|(squadron, _, membership)|
                membership == capture.membership && squadron.installation() == Some(capture.installation)
                    && squadron.identity().is_some_and(|identity| std::sync::Arc::ptr_eq(&identity, &capture.baseline)));
            if !current {
                drop(input);
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            }
            match crate::space::fighters::refresh_custody(actor, fighter, capture.token, capture.membership) {
                crate::space::fighters::CustodyRefresh::PendingLoss => {
                    actor.release_pending_combat(fighter, capture.token, capture.membership);
                    drop(input);
                    drop(state);
                    (ReturnStatus::PendingLoss, Some(guards), None)
                }
                crate::space::fighters::CustodyRefresh::Ready(snapshot, facts) => {
                    let Some((token, old)) = capture.transition.entries.first_mut() else {
                        drop(input);
                        drop(state);
                        return (ReturnStatus::Refused, Some(guards), None);
                    };
                    if *token != capture.token || snapshot.item_id != fighter || snapshot.generation != capture.membership {
                        drop(input);
                        drop(state);
                        return (ReturnStatus::Refused, Some(guards), None);
                    }
                    let old_snapshot = std::mem::replace(old, snapshot);
                    let old_facts = std::mem::replace(&mut capture.transition.facts, facts);
                    capture.guards = Some(guards);
                    drop(input);
                    drop(state);
                    (ReturnStatus::Ready, None, Some((old_snapshot, old_facts)))
                }
                crate::space::fighters::CustodyRefresh::Refused => {
                    drop(input);
                    drop(state);
                    (ReturnStatus::Refused, Some(guards), None)
                }
            }
        }).await.ok_or_else(refuse)?;
        let (status, gate, replaced) = result;
        drop(gate);
        drop(replaced);
        Ok(status)
    }

    /// Linearize the custody write against the retained pre-transaction lane.
    fn admit_custody_write(&self, hull: i64, live: &Arc<Live>, fighter: i64) -> bool {
        let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
        let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| std::sync::Arc::ptr_eq(&lane.live, live)
            && lane.child_active && lane.stage == RunStage::PendingLoss) else { return false; };
        let input = infinity_core::poison::lock_or_exit(live.input.lock());
        let xid = infinity_core::poison::lock_or_exit(live.xid.lock());
        let ready = matches!(input.as_ref(), Some(Input::Custody { capture: Some(capture), .. })
            if capture.squadron == fighter && capture.guards.as_ref().is_some_and(|guards| guards.gate.is_some() && guards.market.is_some())
                && capture.written.is_none());
        if !ready || xid.is_some() { return false; }
        lane.stage = RunStage::ReturnWriting;
        lane.resume_requested = false;
        true
    }

    /// Commit the retained custody write inside one native transaction.
    pub(in crate::services::fighters) async fn write_custody(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>, fighter: i64,
    ) -> Result<(), CallError> {
        use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let mut roots = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Custody { capture: Some(capture), .. }) = input.as_ref() else { return Err(refuse()) };
            let Some((token, snapshot)) = capture.transition.entries.first() else { return Err(refuse()) };
            if *token != capture.token || snapshot.item_id != fighter || snapshot.generation != capture.membership
                || capture.written.is_some() { return Err(refuse()); }
            let mut roots = vec![capture.kind.ship(), fighter];
            if let Some(facts) = &capture.transition.facts {
                for captured in facts.captures() {
                    match captured {
                        crate::space::combat::squadron::DirtyConditionCapture::Single(value) => roots.push(value.item_id),
                        crate::space::combat::squadron::DirtyConditionCapture::Squadron(value) => roots.push(value.item_id),
                    }
                }
            }
            roots
        };
        roots.sort_unstable();
        roots.dedup();
        let requests: Vec<_> = roots.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
        let hull = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Custody { capture: Some(capture), .. }) = input.as_ref() else { return Err(refuse()) };
            capture.kind.ship()
        };
        if !self.admit_custody_write(hull, live, fighter) { return Err(refuse()); }
        let live_tx = live.clone();
        let sde = world.sde().clone();
        let db = live.db.clone();
        db.transaction(|tx, managed: &mut Outbox<()>| {
            let live = live_tx.clone();
            let sde = sde.clone();
            let requests = requests.clone();
            Box::pin(async move {
                let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await.map_err(NoRetry)?;
                if requests.iter().any(|request| !locks.is_write_locked(request.item_id)) { return Err(NoRetry(refuse())); }
                let (kind, baseline, snapshot, facts) = {
                    let input = infinity_core::poison::lock_or_exit(live.input.lock());
                    let Some(Input::Custody { capture: Some(capture), .. }) = input.as_ref() else { return Err(NoRetry(refuse())); };
                    let Some((token, snapshot)) = capture.transition.entries.first() else { return Err(NoRetry(refuse())); };
                    if *token != capture.token || snapshot.item_id != fighter || snapshot.generation != capture.membership
                        || capture.written.is_some() {
                        return Err(NoRetry(refuse()));
                    }
                    (capture.kind.clone(), capture.baseline.clone(), snapshot.clone(), capture.transition.facts.clone())
                };
                let (ship, owner, system) = match &kind {
                    CustodyKind::Abandon { ship, owner, system, .. } => (*ship, *owner, *system),
                    CustodyKind::Scoop { ship, owner, system, .. } => (*ship, *owner, *system),
                };
                let Some(hull_row) = locks.row(ship) else { return Err(NoRetry(refuse())); };
                if hull_row.owner_id != owner || hull_row.location_id != system || hull_row.flag_id != 0
                    || !hull_row.singleton || hull_row.quantity != 1 || hull_row.jump_clone_id.is_some() {
                    return Err(NoRetry(refuse()));
                }
                capture(tx, &live).await?;
                let written = match &kind {
                    CustodyKind::Abandon { .. } => custody::write_abandon_in(
                        tx, &kind, &baseline, &snapshot, facts.as_deref(), managed, Outbox::default(),
                    ).await.map_err(NoRetry)?,
                    CustodyKind::Scoop { .. } => custody::write_scoop_in(
                        tx, &kind, &baseline, &snapshot, facts.as_deref(), &sde, managed, Outbox::default(),
                    ).await.map_err(NoRetry)?,
                };
                {
                    let mut input = infinity_core::poison::lock_or_exit(live.input.lock());
                    match input.as_mut() {
                        Some(Input::Custody { capture: Some(capture), .. })
                            if capture.squadron == fighter && capture.written.is_none() && written.matches(capture) => {
                                capture.written = Some(written);
                            }
                        _ => return Err(NoRetry(refuse())),
                    }
                }
                seal(&live, Answer::Custody, Outbox::default())?;
                Ok(())
            })
        }, |(), _| async move { Ok(()) }).await.map_err(|error: NoRetry| error.0)
    }

    /// One complete Abandon: durable admission, no-contact capture, drained
    /// pending losses, the write, the Seal and the committed publication.
    pub(in crate::services::fighters) async fn run_abandon(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>, identity: &infinity_service::identity::Identity, fighter: i64,
    ) -> Result<BusinessStep, CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        if !live.has_custody_capture(fighter) {
            let kind = custody::admit_abandon(&live.db, world.sde(), identity, fighter).await?;
            if !self.capture_custody(world, live, kind).await? { return Err(refuse()); }
        }
        match self.refresh_custody(world, live, fighter).await? {
            ReturnStatus::PendingLoss => return Ok(BusinessStep::PendingLoss),
            ReturnStatus::Refused => return Err(refuse()),
            ReturnStatus::Ready => {}
        }
        self.write_custody(world, live, fighter).await?;
        Ok(BusinessStep::Finished)
    }

    /// One complete Scoop: hold and physical abandonment checks, the same
    /// capture/drain/write chain, then actor removal after commit.
    pub(in crate::services::fighters) async fn run_scoop(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>, identity: &infinity_service::identity::Identity, fighter: i64, flag: i64,
    ) -> Result<BusinessStep, CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let flag = i32::try_from(flag).map_err(|_| refuse())?;
        if !live.has_custody_capture(fighter) {
            let kind = custody::admit_scoop(&live.db, world.sde(), identity, fighter, flag).await?;
            if !self.capture_custody(world, live, kind).await? { return Err(refuse()); }
        }
        match self.refresh_custody(world, live, fighter).await? {
            ReturnStatus::PendingLoss => return Ok(BusinessStep::PendingLoss),
            ReturnStatus::Refused => return Err(refuse()),
            ReturnStatus::Ready => {}
        }
        self.write_custody(world, live, fighter).await?;
        Ok(BusinessStep::Finished)
    }
}
