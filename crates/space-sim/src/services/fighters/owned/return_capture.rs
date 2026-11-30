//! Retained fighter return capture and its write-pass guards.
use super::*;
pub(super) struct ReturnWriteGuards {
    pub(super) gate: Option<tokio::sync::OwnedMutexGuard<()>>,
    pub(super) ships: Option<crate::space::ship_locks::ShipGuards>,
    pub(super) market: Option<infinity_economy::market::economy_lock::Guard>,
}
impl Drop for ReturnWriteGuards {
    fn drop(&mut self) {
        drop(self.gate.take());
        drop(self.ships.take());
        drop(self.market.take());
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReturnDisposition { Removed, ReleasedToLive }

pub(super) struct ReturnSceneReceipt {
    ball: crate::space::system::observers::BallToken,
    installation: u64,
    membership: u64,
    token: u64,
    disposition: ReturnDisposition,
}

#[derive(Clone, Copy)]
struct AbortView {
    system: i64,
    ship: i64,
    ball: crate::space::system::observers::BallToken,
    installation: u64,
    membership: u64,
    token: u64,
    contact: u64,
    released: bool,
}

fn abort_view(input: &Input) -> Option<AbortView> {
    let Input::Completion { task, returning: Some(capture), .. } = input else { return None };
    let released = capture.receipt.as_ref().is_some_and(|receipt| receipt.disposition == ReturnDisposition::ReleasedToLive
        && receipt.ball == capture.ball && receipt.installation == capture.installation
        && receipt.membership == capture.membership && receipt.token == capture.token);
    Some(AbortView { system: capture.system, ship: task.squadron, ball: capture.ball, installation: capture.installation,
        membership: capture.membership, token: capture.token, contact: capture.contact, released })
}

fn store_abort_receipt(input: &mut Input, view: AbortView) -> bool {
    let Input::Completion { task, returning: Some(capture), .. } = input else { return false };
    if task.squadron != view.ship || capture.system != view.system || capture.ball != view.ball
        || capture.installation != view.installation || capture.membership != view.membership
        || capture.token != view.token || capture.contact != view.contact || capture.receipt.is_some() { return false; }
    capture.receipt = Some(ReturnSceneReceipt { ball: view.ball, installation: view.installation,
        membership: view.membership, token: view.token, disposition: ReturnDisposition::ReleasedToLive });
    capture.transition.disarm();
    true
}


pub(super) struct ReturnCapture {
    pub(super) system: i64,
    pub(super) contact: u64,
    pub(super) membership: u64,
    ball: crate::space::system::observers::BallToken,
    installation: u64,
    pub(super) token: u64,
    pub(super) baseline: Arc<crate::space::combat::squadron::InstallIdentity>,
    pub(super) plan: Option<Arc<super::super::returning::RefuelPlan>>,
    pub(super) written: Option<super::super::returning::ReturnWritten>,
    pub(super) terminal: Option<super::terminal::TerminalWritten>,
    pub(super) guards: Option<ReturnWriteGuards>,
    pub(super) receipt: Option<ReturnSceneReceipt>,
    pub(super) transition: crate::space::system::boarding::CombatTransition,
}

impl Live {
    pub(super) fn has_return_capture(&self, expected: &OwnedTask) -> bool {
        let input = infinity_core::poison::lock_or_exit(self.input.lock());
        matches!(input.as_ref(), Some(Input::Completion { task, returning: Some(_), .. }) if task == expected)
    }

    /// Keep the original armed transition only for the matching completion.
    /// The actor must validate the contact and system before this handoff.
    pub(super) fn retain_return(&self, expected: &OwnedTask, capture: ReturnCapture) -> Result<(), ReturnCapture> {
        let matches_entry = matches!(capture.transition.entries.as_slice(),
            [(token, snapshot)] if *token == capture.token && snapshot.item_id == expected.squadron
                && snapshot.generation == capture.membership);
        if !matches_entry || capture.system != expected.item_location || expected.item_flag != 0 {
            return Err(capture);
        }
        let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
        let xid = infinity_core::poison::lock_or_exit(self.xid.lock());
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        let accepted = match input.as_mut() {
            Some(Input::Completion { task, returning: slot, .. })
                if task == expected && slot.is_none() && xid.is_none() && seal.is_none() => {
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

    /// Release the write-pass market guard while retaining the condition gate.
    pub(super) fn finish_return_write(&self) -> bool {
        let take_market = |input: &mut Input| match input {
            Input::Completion { returning: Some(capture), .. } => capture.guards.as_mut().and_then(|guards| guards.market.take()),
            Input::Start { guards, .. } => guards.as_mut().and_then(|guards| guards.market.take()),
            Input::Custody { capture, .. } => capture.as_mut().and_then(|capture| capture.guards.as_mut()).and_then(|guards| guards.market.take()),
            _ => None,
        };
        let market = infinity_core::poison::lock_or_exit(self.input.lock()).as_mut().and_then(take_market)
            .or_else(|| infinity_core::poison::lock_or_exit(self.seal.lock()).as_mut().and_then(|seal| take_market(&mut seal._input)));
        let released = market.is_some();
        drop(market);
        released
    }

    fn return_abort_view(&self) -> Option<(bool, AbortView)> {
        let view = {
            let input = infinity_core::poison::lock_or_exit(self.input.lock());
            input.as_ref().and_then(abort_view)
        };
        if let Some(view) = view { return Some((false, view)); }
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        seal.as_ref().filter(|seal| !seal.committed).and_then(|seal| abort_view(&seal._input)).map(|view| (true, view))
    }

    pub(in crate::services::fighters) fn return_abort_system(&self) -> Option<i64> {
        self.return_abort_view().map(|(_, view)| view.system)
    }

    pub(in crate::services::fighters) fn has_return_abort_receipt(&self) -> bool {
        self.return_abort_view().is_some_and(|(_, view)| view.released)
    }

    pub(in crate::services::fighters) fn abort_return_in_actor(&self, actor: &mut crate::space::System) -> Result<(), CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (sealed, view) = self.return_abort_view().ok_or_else(refuse)?;
        if view.released { return Ok(()); }
        let installed = actor.installed_squadron(view.ship).is_some_and(|(squadron, _, generation)|
            generation == view.membership && squadron.installation() == Some(view.installation));
        if !actor.ball_token_current(view.ball) || !installed
            || crate::space::fighters::return_pending_loss(actor, view.ship, view.token, view.membership, view.contact) != Some(false) {
            return Err(refuse());
        }
        if !actor.cancel_combat_transition(view.ship, view.token, view.membership) { return Err(refuse()); }
        let recorded = if sealed {
            let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            seal.as_mut().filter(|seal| !seal.committed).is_some_and(|seal| store_abort_receipt(&mut seal._input, view))
        } else {
            let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
            input.as_mut().is_some_and(|input| store_abort_receipt(input, view))
        };
        if recorded { Ok(()) } else { Err(refuse()) }
    }

    pub(in crate::services::fighters) fn has_return_receipt(&self) -> bool {
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        matches!(seal.as_ref(), Some(Seal { committed: true, _input: Input::Completion { returning: Some(capture), .. }, .. })
            if capture.receipt.as_ref().is_some_and(|receipt| receipt.disposition == ReturnDisposition::Removed && receipt.ball == capture.ball
                && receipt.installation == capture.installation && receipt.membership == capture.membership && receipt.token == capture.token))
    }

    /// Apply a proven placement once to the exact original actor incarnation.
    pub(in crate::services::fighters) fn publish_return_in_actor(&self, actor: &mut crate::space::System) -> Result<(), CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (ship, ball, installation, membership, token, contact, facts, checkpoint) = {
            let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            let Some(Seal { committed: true, _input: Input::Completion { task, returning: Some(capture), .. }, .. }) = seal.as_ref() else { return Err(refuse()) };
            if let Some(receipt) = &capture.receipt {
                return if receipt.disposition == ReturnDisposition::Removed && receipt.ball == capture.ball && receipt.installation == capture.installation
                    && receipt.membership == capture.membership && receipt.token == capture.token { Ok(()) } else { Err(refuse()) };
            }
            let Some((plan, written)) = capture.plan.as_ref().zip(capture.written.as_ref()) else { return Err(refuse()) };
            if !written.matches_task(task, plan) { return Err(refuse()); }
            (task.squadron, capture.ball, capture.installation, capture.membership, capture.token, capture.contact,
                capture.transition.facts.clone(), Arc::clone(written.checkpoint()))
        };
        let valid_installation = actor.installed_squadron(ship).is_some_and(|(squadron, _, generation)|
            generation == membership && squadron.installation() == Some(installation));
        if !actor.ball_token_current(ball) || !valid_installation
            || crate::space::fighters::return_pending_loss(actor, ship, token, membership, contact) != Some(false) {
            return Err(refuse());
        }
        if let Some(facts) = &facts { facts.acknowledge(actor, &checkpoint); }
        if actor.remove_ball(ship).is_none() || !actor.commit_combat_transition(ship, token) { return Err(refuse()); }
        let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        let Some(Seal { committed: true, _input: Input::Completion { returning: Some(capture), .. }, .. }) = seal.as_mut() else { return Err(refuse()) };
        if capture.ball != ball || capture.installation != installation || capture.membership != membership
            || capture.token != token || capture.receipt.is_some() { return Err(refuse()); }
        capture.receipt = Some(ReturnSceneReceipt { ball, installation, membership, token, disposition: ReturnDisposition::Removed });
        capture.transition.disarm();
        Ok(())
    }
    /// Remove the frozen record of a squadron whose final member loss is already committed.
    pub(in crate::services::fighters) fn publish_terminal_return_in_actor(&self, actor: &mut crate::space::System) -> Result<(), CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (ship, ball, installation, membership, token, contact) = {
            let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            let Some(Seal { committed: true, _input: Input::Completion { task, returning: Some(capture), .. }, .. }) = seal.as_ref() else { return Err(refuse()) };
            let Some(written) = &capture.terminal else { return Err(refuse()) };
            if !written.matches(task) { return Err(refuse()); }
            if let Some(receipt) = &capture.receipt {
                return if receipt.disposition == ReturnDisposition::Removed && receipt.ball == capture.ball
                    && receipt.installation == capture.installation && receipt.membership == capture.membership
                    && receipt.token == capture.token { Ok(()) } else { Err(refuse()) };
            }
            (task.squadron, capture.ball, capture.installation, capture.membership, capture.token, capture.contact)
        };
        if actor.ball_token_current(ball) { return Err(refuse()); }
        if !crate::space::fighters::release_terminal_return(actor, ship, token, membership, contact, ball) { return Err(refuse()); }
        let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        let Some(Seal { committed: true, _input: Input::Completion { returning: Some(capture), .. }, .. }) = seal.as_mut() else { return Err(refuse()) };
        if capture.ball != ball || capture.installation != installation || capture.membership != membership
            || capture.token != token || capture.receipt.is_some() || capture.terminal.is_none() { return Err(refuse()); }
        capture.receipt = Some(ReturnSceneReceipt { ball, installation, membership, token, disposition: ReturnDisposition::Removed });
        capture.transition.disarm();
        Ok(())
    }
}

impl Owner {
    /// Commit the already prepared return under the complete checkpoint root set.
    pub(in crate::services::fighters) async fn complete_return(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>, task: &OwnedTask,
    ) -> Result<Completion, CallError> {
        use infinity_storage::dao::items::parent_locks::{LockRequest, LockStrength};
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let (terminal, mut roots) = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Completion { task: original, returning: Some(capture), .. }) = input.as_ref() else { return Err(refuse()) };
            let Some((token, snapshot)) = capture.transition.entries.first() else { return Err(refuse()) };
            if original != task || *token != capture.token || snapshot.item_id != task.squadron
                || snapshot.generation != capture.membership { return Err(refuse()); }
            let terminal = capture.plan.is_none();
            let mut roots = vec![task.ship];
            if !terminal {
                roots.push(task.squadron);
                if let Some(facts) = &capture.transition.facts {
                    for captured in facts.captures() {
                        match captured {
                            crate::space::combat::squadron::DirtyConditionCapture::Single(value) => roots.push(value.item_id),
                            crate::space::combat::squadron::DirtyConditionCapture::Squadron(value) => roots.push(value.item_id),
                        }
                    }
                }
            }
            (terminal, roots)
        };
        roots.sort_unstable();
        roots.dedup();
        let requests: Vec<_> = roots.iter().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update }).collect();
        if !self.admit_return_write(task.ship, live, task) { return Err(refuse()); }
        let owner = self.clone();
        let live = live.clone();
        let task = task.clone();
        let sde = world.sde().clone();
        let db = live.db.clone();
        db.transaction(|tx, managed: &mut Outbox<()>| {
            let owner = owner.clone();
            let live = live.clone();
            let task = task.clone();
            let sde = sde.clone();
            let requests = requests.clone();
            let terminal = terminal;
            Box::pin(async move {
                let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &[]).await.map_err(NoRetry)?;
                if requests.iter().any(|request| !locks.is_write_locked(request.item_id)) { return Err(NoRetry(refuse())); }
                let Some(carrier) = locks.row(task.ship) else { return Err(NoRetry(refuse())); };
                if carrier.owner_id != task.controller || carrier.flag_id != 0 || !carrier.singleton
                    || carrier.quantity != 1 || carrier.jump_clone_id.is_some()
                    || (!terminal && carrier.location_id != task.item_location) {
                    return Err(NoRetry(refuse()));
                }
                let result = super::super::lifecycle::complete_owned(tx, managed, &sde, &task,
                    infinity_core::time::filetime_now(), &owner, &live).await.map_err(NoRetry)?;
                drop(locks);
                Ok(result.map_or(Completion::NotDue, Completion::Applied))
            })
        }, |completion, _| async move { Ok(completion) }).await.map_err(|error: NoRetry| error.0)
    }

    /// Execute the original retained landing in the caller's already locked transaction.
    pub(in crate::services::fighters) async fn write_return_in<E: Send>(
        &self, tx: &Transaction<'_>, hull: i64, live: &Arc<Live>, task: &OwnedTask,
        sde: &Arc<infinity_sde::Sde>, managed: &mut crate::db::outbox::Outbox<E>,
    ) -> Result<Completion, NoRetry> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let terminal = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Completion { returning: Some(capture), .. }) = input.as_ref() else { return Err(NoRetry(refuse())) };
            capture.plan.is_none()
        };
        if terminal { return self.write_terminal_return_in(tx, hull, live, task).await; }
        if !self.return_write_admitted(hull, live, task) { return Err(NoRetry(refuse())); }
        let (baseline, snapshot, facts, plan) = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Completion { task: original, returning: Some(capture), .. }) = input.as_ref() else { return Err(NoRetry(refuse())) };
            let Some(plan) = capture.plan.as_ref() else { return Err(NoRetry(refuse())) };
            let Some((token, snapshot)) = capture.transition.entries.first() else { return Err(NoRetry(refuse())) };
            if original != task || *token != capture.token || snapshot.item_id != task.squadron || snapshot.generation != capture.membership {
                return Err(NoRetry(refuse()));
            }
            (capture.baseline.clone(), snapshot.clone(), capture.transition.facts.clone(), Arc::clone(plan))
        };
        let definitions = crate::lua::retained_content(&task.content_namespace, &task.content_version)?
            .fighters().ok_or_else(refuse)?.clone();
        let spec = definitions.carrier.iter().find(|spec| spec.type_id == task.item_type).ok_or_else(refuse)?;
        capture(tx, live).await?;
        let written = super::super::returning::write_in(
            tx, task, &baseline, &snapshot, facts.as_deref(), &plan, spec, sde, managed, Outbox::default(),
        ).await?;
        let retained = {
            let mut input = infinity_core::poison::lock_or_exit(live.input.lock());
            match input.as_mut() {
                Some(Input::Completion { task: original, returning: Some(capture), .. })
                    if original == task && capture.written.is_none()
                        && capture.plan.as_ref().is_some_and(|current| Arc::ptr_eq(current, &plan))
                        && written.matches_task(task, &plan) => {
                            capture.written = Some(written);
                            Ok(())
                        }
                _ => Err(written),
            }
        };
        if retained.is_err() { drop(retained); return Err(NoRetry(refuse())); }
        let completion = Completion::Applied(crate::space::fighters::tubes::REFUELLING);
        seal(live, Answer::Deadline(completion), Outbox::default())?;
        Ok(completion)
    }

    /// Freeze an already claimed, due return and retain it before leaving the actor.
    pub(in crate::services::fighters) async fn capture_due_return(
        self: &Arc<Self>, world: &Arc<World>, hull: i64, live: &Arc<Live>,
        expected: &OwnedTask, contact: u64,
    ) -> Result<bool, CallError> {
        let _market = infinity_economy::market::lock().await;
        let _gate = world.lock_condition_snapshot(expected.item_location).await
            .map_err(|_| notify_error(infinity_core::messages::fighters::UNAVAILABLE))?;
        let owner = self.clone();
        let live = live.clone();
        let task = expected.clone();
        let system = task.item_location;
        world.with(system, move |actor| {
            if infinity_core::time::filetime_now() < task.deadline || !actor.owns_contact(task.squadron, contact) { return false; }
            let Some((squadron, _, membership)) = actor.installed_squadron(task.squadron) else { return false };
            let Some(installation) = squadron.installation() else { return false };
            let Some(identity) = squadron.identity() else { return false };
            let valid_members = squadron.members().iter().enumerate().all(|(index, member)| {
                identity.members.get(usize::from(member.ordinal)).and_then(Option::as_ref).is_some_and(|original|
                    original.roster_generation == member.roster_generation && original.ordinal == member.ordinal && original.incarnation == member.incarnation)
                    && !squadron.members()[..index].iter().any(|other| other.ordinal == member.ordinal || other.incarnation == member.incarnation)
            });
            let Some(ball) = actor.capture_ball(task.squadron) else { return false };
            if identity.item != task.squadron || identity.system != system || identity.owner != task.item_owner
                || identity.type_id != task.item_type || identity.roster_generation != task.roster_generation
                || identity.controller_ship != Some(hull) || task.ship != hull
                || identity.tube_flag != Some(task.tube_flag)
                || !valid_members || task.landing.as_ref().is_none_or(|authority| authority.contact != contact || authority.identity != *identity) { return false; }
            let mut state = infinity_core::poison::lock_or_exit(owner.state.lock());
            let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, &live)
                && lane.child_active && matches!(lane.stage, RunStage::Business | RunStage::PendingLoss)) else { return false };
            let Some(transition) = actor.begin_condition_transitions(&[task.squadron]) else { return false };
            let Some((token, snapshot)) = transition.entries.first() else { drop(state); drop(transition); return false };
            let token = *token;
            if snapshot.generation != membership { drop(state); drop(transition); return false; }
            let weak_owner = Arc::downgrade(&owner);
            let weak_live = Arc::downgrade(&live);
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
            if !actor.mark_pending_fighter_return(task.squadron, token, membership, callback, wake) {
                drop(state);
                drop(transition);
                return false;
            }
            let capture = ReturnCapture { system, contact, membership, ball, installation, token, baseline: identity, plan: None, written: None, terminal: None, guards: None, receipt: None, transition };
            match live.retain_return(&task, capture) {
                Ok(()) => {
                    lane.stage = RunStage::PendingLoss;
                    actor.release_pending_combat(task.squadron, token, membership);
                    true
                }
                Err(capture) => { drop(state); drop(capture); false }
            }
        }).await.ok_or_else(|| notify_error(infinity_core::messages::fighters::UNAVAILABLE))
    }

    /// Refresh the same retained transition after its member-loss dependencies drain.
    pub(in crate::services::fighters) async fn refresh_return(
        self: &Arc<Self>, world: &Arc<World>, hull: i64, live: &Arc<Live>,
        expected: &OwnedTask,
    ) -> Result<ReturnStatus, CallError> {
        {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            if matches!(input.as_ref(), Some(Input::Completion { returning: Some(capture), .. }) if capture.guards.is_some() || capture.plan.is_some() || capture.terminal.is_some()) {
                return Ok(ReturnStatus::Refused);
            }
        }
        let definitions = crate::lua::retained_content(&expected.content_namespace, &expected.content_version)?
            .fighters().ok_or_else(|| notify_error(infinity_core::messages::fighters::UNAVAILABLE))?.clone();
        let spec = definitions.carrier.iter().find(|spec| spec.type_id == expected.item_type)
            .cloned().ok_or_else(|| notify_error(infinity_core::messages::fighters::UNAVAILABLE))?;
        let sde = world.sde().clone();
        let market = infinity_economy::market::lock().await;
        let ships = world.lock_ships(&[hull, expected.squadron]).await;
        let gate = world.lock_condition_snapshot(expected.item_location).await
            .map_err(|_| notify_error(infinity_core::messages::fighters::UNAVAILABLE))?;
        let guards = ReturnWriteGuards { gate: Some(gate), ships: Some(ships), market: Some(market) };
        let owner = self.clone();
        let live = live.clone();
        let task = expected.clone();
        let result = world.with(task.item_location, move |actor| {
            let mut state = infinity_core::poison::lock_or_exit(owner.state.lock());
            let Some(_lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, &live)
                && lane.child_active && lane.stage == RunStage::PendingLoss) else {
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            };
            let mut input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Completion { task: original, returning: Some(capture), .. }) = input.as_mut() else {
                drop(input);
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            };
            if *original != task || capture.system != task.item_location || capture.guards.is_some() || capture.plan.is_some() || capture.terminal.is_some() {
                drop(input);
                drop(state);
                return (ReturnStatus::Refused, Some(guards), None);
            }
            let refreshed = crate::space::fighters::refresh_return(actor, task.squadron, capture.token, capture.membership, capture.contact,
                capture.installation, &capture.baseline,
                |fit, key, snapshot| super::super::returning::service_duration_ms(&fit.dogma, key, &sde, &spec, snapshot));
            match refreshed {
                crate::space::fighters::ReturnRefresh::PendingLoss => {
                    actor.release_pending_combat(task.squadron, capture.token, capture.membership);
                    drop(input);
                    drop(state);
                    (ReturnStatus::PendingLoss, Some(guards), None)
                }
                crate::space::fighters::ReturnRefresh::Terminal => {
                    actor.release_pending_combat(task.squadron, capture.token, capture.membership);
                    capture.guards = Some(guards);
                    drop(input);
                    drop(state);
                    (ReturnStatus::Ready, None, None)
                }
                crate::space::fighters::ReturnRefresh::Ready(snapshot, facts, duration, at) => {
                    let Some(plan) = super::super::returning::plan_refuel(&task, duration, at) else {
                        drop(input);
                        drop(state);
                        return (ReturnStatus::Refused, Some(guards), None);
                    };
                    let Some((token, old)) = capture.transition.entries.first_mut() else {
                        drop(input);
                        drop(state);
                        return (ReturnStatus::Refused, Some(guards), None);
                    };
                    if *token != capture.token || snapshot.item_id != task.squadron || snapshot.generation != capture.membership {
                        drop(input);
                        drop(state);
                        return (ReturnStatus::Refused, Some(guards), None);
                    }
                    let old_snapshot = std::mem::replace(old, snapshot);
                    let old_facts = std::mem::replace(&mut capture.transition.facts, facts);
                    capture.plan = Some(Arc::new(plan));
                    capture.guards = Some(guards);
                    drop(input);
                    drop(state);
                    (ReturnStatus::Ready, None, Some((old_snapshot, old_facts)))
                }
                crate::space::fighters::ReturnRefresh::Refused => {
                    drop(input);
                    drop(state);
                    (ReturnStatus::Refused, Some(guards), None)
                }
            }
        }).await.ok_or_else(|| notify_error(infinity_core::messages::fighters::UNAVAILABLE))?;
        let (status, gate, replaced) = result;
        drop(gate);
        drop(replaced);
        Ok(status)
    }
}

#[derive(Clone, Copy)]
struct StartAbortView { system: i64, released: bool }

fn start_abort_view(input: &Input) -> Option<StartAbortView> {
    let Input::Start { claim, released, .. } = input else { return None };
    let claim = claim.as_ref()?;
    Some(StartAbortView {
        system: claim.system(),
        released: released.as_ref().is_some_and(|receipt| receipt.matches(claim)),
    })
}

impl Live {
    fn start_abort_system(&self) -> Option<i64> {
        let input = infinity_core::poison::lock_or_exit(self.input.lock());
        if let Some(view) = input.as_ref().and_then(start_abort_view) { return Some(view.system); }
        drop(input);
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        seal.as_ref().filter(|seal| !seal.committed).and_then(|seal| start_abort_view(&seal._input)).map(|view| view.system)
    }

    fn has_start_abort_receipt(&self) -> bool {
        let input = infinity_core::poison::lock_or_exit(self.input.lock());
        if input.as_ref().and_then(start_abort_view).is_some_and(|view| view.released) { return true; }
        drop(input);
        let seal = infinity_core::poison::lock_or_exit(self.seal.lock());
        seal.as_ref().filter(|seal| !seal.committed).and_then(|seal| start_abort_view(&seal._input)).is_some_and(|view| view.released)
    }

    /// Either retained failure driver: a due-return cancel keeps its contact,
    /// a failed Start must release its new claim, a failed custody capture its transition.
    pub(in crate::services::fighters) fn abort_system(&self) -> Option<i64> {
        self.return_abort_system().or_else(|| self.start_abort_system()).or_else(|| self.custody_abort_system())
    }

    pub(in crate::services::fighters) fn has_abort_receipt(&self) -> bool {
        self.has_return_abort_receipt() || self.has_start_abort_receipt() || self.has_custody_abort_receipt()
    }

    /// Release the original Start claim in the actor turn. The non-clone claim
    /// is taken out under the owner mutex, released with the mutex dropped, and
    /// restored with its real receipt so only a matching release terminalizes.
    pub(in crate::services::fighters) fn abort_start_in_actor(&self, actor: &mut crate::space::System) -> Result<(), CallError> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let mut taken = None;
        let mut already = false;
        {
            let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
            if let Some(Input::Start { claim, released, .. }) = input.as_mut() {
                if claim.as_ref().is_some_and(|claim| released.as_ref().is_some_and(|receipt| receipt.matches(claim))) {
                    already = true;
                } else {
                    taken = Some((false, claim.take()));
                }
            }
        }
        if already { return Ok(()); }
        if taken.is_none() {
            let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            if let Some(Seal { _input: Input::Start { claim, released, .. }, .. }) = seal.as_mut().filter(|seal| !seal.committed) {
                if claim.as_ref().is_some_and(|claim| released.as_ref().is_some_and(|receipt| receipt.matches(claim))) {
                    already = true;
                } else {
                    taken = Some((true, claim.take()));
                }
            }
        }
        if already { return Ok(()); }
        let Some((sealed, claim)) = taken else { return Err(refuse()); };
        let Some(claim) = claim else { return Err(refuse()); };
        let released = claim.release(actor);
        let succeeded = released.is_some();
        let restored = if sealed {
            let mut seal = infinity_core::poison::lock_or_exit(self.seal.lock());
            match seal.as_mut().filter(|seal| !seal.committed) {
                Some(Seal { _input: Input::Start { claim: slot, released: receipt, .. }, .. }) if slot.is_none() => {
                    *slot = Some(claim);
                    *receipt = released;
                    true
                }
                _ => false,
            }
        } else {
            let mut input = infinity_core::poison::lock_or_exit(self.input.lock());
            match input.as_mut() {
                Some(Input::Start { claim: slot, released: receipt, .. }) if slot.is_none() => {
                    *slot = Some(claim);
                    *receipt = released;
                    true
                }
                _ => false,
            }
        };
        if !restored || !succeeded { return Err(refuse()); }
        Ok(())
    }
}

impl Owner {
    /// Start the authored one-second Landing from a real physical claim.
    ///
    /// The lane is already reserved by admission. This takes the original
    /// market then condition-gate order, creates and retains the non-clone
    /// claim in one actor turn, then captures the native id immediately before
    /// the first business write and CASes the LANDING header, tube, task,
    /// deadline and schedule in that one transaction. Success keeps the claim
    /// for the due task; it is not a return placement.
    pub(in crate::services::fighters) async fn begin_landing(
        self: &Arc<Self>, world: &Arc<World>, live: &Arc<Live>,
        identity: infinity_service::identity::Identity, fighter: i64, tube: i64,
    ) -> Result<(), CallError> {
        use infinity_storage::dao::fighters::tubes::Tube;
        use crate::space::fighters::tubes::{tube_slot, INSPACE, LANDING};
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        let sde = world.sde().clone();
        let carrier = super::super::admission::carrier(&live.db, &sde, &identity).await?;
        let flag = i32::try_from(tube).map_err(|_| refuse())?;
        if tube_slot(flag).ok_or_else(refuse)? >= carrier.tubes.tubes { return Err(refuse()); }
        let item = infinity_service::items::load_items(&live.db, &sde, infinity_storage::dao::items::loading::ItemQuery::Id(fighter)).await
            .map_err(infinity_service::call::db_err)?.into_iter().next().ok_or_else(refuse)?;
        if item.owner_id != carrier.owner || item.location_id != carrier.system || item.flag_id != 0 || !item.singleton
            || item.category_id != i64::from(infinity_core::consts::CATEGORY_FIGHTER) || item.quantity <= 0 { return Err(refuse()); }
        let record = infinity_storage::dao::fighters::read(&live.db, fighter).await.map_err(infinity_service::call::db_err)?.ok_or_else(refuse)?;
        if record.controller_ship_id != Some(carrier.ship) || record.controller_character_id != Some(identity.char_id)
            || record.state != INSPACE { return Err(refuse()); }
        let row = infinity_storage::dao::fighters::tubes::list(&live.db, carrier.ship).await.map_err(infinity_service::call::db_err)?
            .into_iter().find(|row| row.tube_flag == flag && row.squadron_id == Some(fighter)).ok_or_else(refuse)?;
        if row.phase != INSPACE { return Err(refuse()); }
        let system = item.location_id;
        if system != carrier.system { return Err(refuse()); }

        let market = infinity_economy::market::lock().await;
        let ships = world.lock_ships(&[carrier.ship, fighter]).await;
        let gate = world.lock_condition_snapshot(system).await.map_err(|_| refuse())?;
        let guards = ReturnWriteGuards { gate: Some(gate), ships: Some(ships), market: Some(market) };

        let owner = self.clone();
        let live_actor = live.clone();
        let actor_record = record.clone();
        let (ship, controller) = (carrier.ship, identity.char_id);
        let (item_type, item_singleton) = (item.type_id, item.singleton);
        let admitted = world.with(system, move |actor| {
            let state = infinity_core::poison::lock_or_exit(owner.state.lock());
            if !state.lanes.get(&ship).is_some_and(|lane| Arc::ptr_eq(&lane.live, &live_actor)
                && lane.child_active && lane.stage == RunStage::Business) { return false; }
            let Some(claim) = crate::space::fighters::movement::claim_landing(actor, controller, ship, fighter) else { return false; };
            let expected = claim.identity();
            let valid = expected.item == fighter && expected.system == system
                && expected.type_id == item_type && expected.owner == controller
                && expected.singleton && item_singleton
                && expected.controller_ship == Some(ship) && expected.controller_character == Some(controller)
                && expected.control_epoch == actor_record.control_epoch && expected.roster_generation == actor_record.roster_generation
                && expected.tube_flag == Some(flag)
                && expected.content_namespace == actor_record.content_namespace && expected.content_version == actor_record.content_version;
            if !valid { drop(state); drop(claim.release(actor)); return false; }
            match live_actor.retain_start(claim, guards) {
                Ok(()) => { drop(state); true }
                Err((claim, guards)) => { drop(state); drop(guards); let _ = claim.release(actor); false }
            }
        }).await;
        if admitted != Some(true) { return Err(refuse()); }

        let live = live.clone();
        let sde = sde.clone();
        let record = record.clone();
        let db = live.db.clone();
        db.transaction(|tx, _runner: &mut ()| {
            let live = live.clone();
            let sde = sde.clone();
            let record = record.clone();
            Box::pin(async move {
                let result: Result<(), CallError> = async move {
                    let root = infinity_storage::dao::items::fighters::lock_item(tx, ship).await.map_err(infinity_service::call::db_err)?.ok_or_else(refuse)?;
                    if root.owner_id != controller || root.location_id != system || root.flag_id != 0
                        || !root.singleton || root.quantity != 1 { return Err(refuse()); }
                    let locked = super::super::lifecycle::lock_squadron(tx, fighter).await?;
                    let record_now = infinity_storage::dao::fighters::read(tx, fighter).await.map_err(infinity_service::call::db_err)?.ok_or_else(refuse)?;
                    if record_now.content_namespace != record.content_namespace || record_now.content_version != record.content_version
                        || record_now.controller_ship_id != Some(ship) || record_now.controller_character_id != Some(controller)
                        || record_now.control_epoch != record.control_epoch || record_now.roster_generation != record.roster_generation
                        || record_now.state != INSPACE { return Err(refuse()); }
                    let current = infinity_storage::dao::fighters::tubes::list(tx, ship).await.map_err(infinity_service::call::db_err)?
                        .into_iter().find(|row| row.tube_flag == flag).ok_or_else(refuse)?;
                    if current.squadron_id != Some(fighter) || current.phase != INSPACE || current.task.is_some() { return Err(refuse()); }
                    if locked.owner_id != controller || locked.location_id != system || locked.flag_id != 0
                        || !locked.singleton || locked.type_id != item_type || locked.quantity <= 0 { return Err(refuse()); }
                    let definitions = crate::lua::retained_content(&record.content_namespace, &record.content_version)?
                        .fighters().ok_or_else(refuse)?.clone();
                    let delay = definitions.stage_seconds[3];
                    capture(tx, &live).await?;
                    if infinity_storage::dao::fighters::bind(tx, fighter, record_now.revision, Some(ship), Some(controller), record_now.control_epoch, LANDING)
                        .await.map_err(infinity_service::call::db_err)?.is_none() { return Err(refuse()); }
                    let started_at = infinity_core::time::filetime_now();
                    let deadline = infinity_core::time::filetime_deadline_from_seconds_saturating(started_at, delay);
                    let next = Tube {
                        controller_ship_id: ship, tube_flag: flag, squadron_id: Some(fighter), class: current.class.clone(),
                        task: Some("landing".into()), phase: LANDING.into(),
                        generation: current.generation.checked_add(1).ok_or_else(refuse)?,
                        started_at: Some(started_at), deadline: Some(deadline), revision: current.revision,
                    };
                    let stored = infinity_storage::dao::fighters::tubes::advance(tx, &next).await.map_err(infinity_service::call::db_err)?.ok_or_else(refuse)?;
                    let (contact, authority_identity) = {
                        let input = infinity_core::poison::lock_or_exit(live.input.lock());
                        let Some(Input::Start { claim: Some(claim), .. }) = input.as_ref() else { return Err(refuse()); };
                        (claim.contact(), (*claim.identity()).clone())
                    };
                    let authority = super::super::lifecycle::LandingAuthority { contact, identity: authority_identity };
                    let task = super::super::lifecycle::landing_from_row(tx, &sde, &stored, controller, authority).await?;
                    super::super::lifecycle::schedule(tx, &task).await?;
                    retain_task(&live, task);
                    seal(&live, Answer::Deadline(Completion::Applied(LANDING)), crate::db::outbox::Outbox::default())?;
                    Ok(())
                }.await;
                result.map_err(NoRetry)
            })
        }, |(), _runner| async move { Ok(()) }).await.map_err(|error: NoRetry| error.0)?;
        Ok(())
    }
}
