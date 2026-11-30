//! Final member-loss disposition of one already owned fighter return.
//! The member receipts already exist. This only closes the admitted landing
//! when every original member is proven gone, and it never recreates one.
use super::*;

/// The tube left empty by a proven final loss, and the landing job it released.
pub(super) struct TerminalWritten {
    tube: infinity_storage::dao::fighters::tubes::Tube,
}

impl TerminalWritten {
    pub(super) fn matches(&self, task: &OwnedTask) -> bool {
        self.tube.controller_ship_id == task.ship && self.tube.tube_flag == task.tube_flag
            && self.tube.squadron_id.is_none() && self.tube.task.is_none()
            && self.tube.phase == crate::space::fighters::tubes::EMPTY
            && self.tube.started_at.is_none() && self.tube.deadline.is_none()
            && self.tube.generation == task.generation && self.tube.revision > task.revision
    }
}

impl Owner {
    pub(super) fn terminal(&self, hull: i64, live: &Arc<Live>, result: Result<Answer, CallError>) {
        {
            let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
            let Some(lane) = state.lanes.get_mut(&hull).filter(|lane| Arc::ptr_eq(&lane.live, live)) else { return };
            if lane.stage == RunStage::Terminal { return; }
            lane.stage = RunStage::Terminal;
        }
        self.release(live);
        self.reply(live, result);
        let removed = {
            let mut state = infinity_core::poison::lock_or_exit(self.state.lock());
            if state.lanes.get(&hull).is_some_and(|lane| Arc::ptr_eq(&lane.live, live)) { state.lanes.remove(&hull) } else { None }
        };
        drop(removed);
        self.wake.notify_waiters();
    }

    pub(super) fn release_input(input: &mut Input) -> (Option<tokio::sync::OwnedMutexGuard<()>>, Option<ReturnWriteGuards>, Option<super::super::custody::CustodyGuards>) {
        match input {
            Input::Completion { gate, returning, .. } => (gate.take(), returning.as_mut().and_then(|capture| capture.guards.take()), None),
            Input::Start { guards, .. } => (None, guards.take(), None),
            Input::Custody { capture, .. } => (None, None, capture.as_mut().and_then(|capture| capture.guards.take())),
            _ => (None, None, None),
        }
    }
    fn release(&self, live: &Live) {
        let input_gates = infinity_core::poison::lock_or_exit(live.input.lock()).as_mut().map(Self::release_input);
        let seal_gates = infinity_core::poison::lock_or_exit(live.seal.lock()).as_mut().map(|seal| Self::release_input(&mut seal._input));
        drop((input_gates, seal_gates));
    }
    fn reply(&self, live: &Live, result: Result<Answer, CallError>) {
        let sender = infinity_core::poison::lock_or_exit(live.reply.lock()).take();
        if let Some(sender) = sender { let _ = sender.send(result); }
    }
    /// Close a landing whose every original member is already an irreversible
    /// receipt. A missing or contradictory receipt refuses instead of inventing
    /// a success. The physical item, header and roster must already be gone.
    pub(in crate::services::fighters) async fn write_terminal_return_in(
        &self, tx: &Transaction<'_>, hull: i64, live: &Arc<Live>, task: &OwnedTask,
    ) -> Result<Completion, NoRetry> {
        let refuse = || notify_error(infinity_core::messages::fighters::UNAVAILABLE);
        if !self.return_write_admitted(hull, live, task) { return Err(NoRetry(refuse())); }
        let baseline = {
            let input = infinity_core::poison::lock_or_exit(live.input.lock());
            let Some(Input::Completion { task: original, returning: Some(capture), .. }) = input.as_ref() else { return Err(NoRetry(refuse())) };
            if original != task || capture.plan.is_some() || capture.written.is_some() || capture.terminal.is_some() { return Err(NoRetry(refuse())); }
            capture.baseline.clone()
        };
        let proof = super::super::returning::prove_terminal_in(tx, task, &baseline).await.map_err(infinity_service::call::db_err)?;
        if !matches!(proof, super::super::returning::TerminalProof::Gone) {
            if !self.park_unproved_return(hull, live, task) { return Err(NoRetry(refuse())); }
            return Ok(Completion::NotDue);
        }
        capture(tx, live).await?;
        let row = infinity_storage::dao::fighters::tubes::list(tx, task.ship).await.map_err(infinity_service::call::db_err)?
            .into_iter().find(|row| row.tube_flag == task.tube_flag).ok_or_else(refuse)?;
        if row.squadron_id.is_some() || row.task.is_some() || row.phase != crate::space::fighters::tubes::EMPTY
            || row.started_at.is_some() || row.deadline.is_some() { return Err(NoRetry(refuse())); }
        lifecycle::release_job(tx, task).await?;
        let written = TerminalWritten { tube: row.clone() };
        if !written.matches(task) { return Err(NoRetry(refuse())); }
        {
            let mut input = infinity_core::poison::lock_or_exit(live.input.lock());
            match input.as_mut() {
                Some(Input::Completion { task: original, returning: Some(capture), .. })
                    if original == task && capture.terminal.is_none() && capture.written.is_none() => {
                        capture.terminal = Some(written);
                    }
                _ => return Err(NoRetry(refuse())),
            }
        }
        let completion = Completion::Applied(crate::space::fighters::tubes::EMPTY);
        seal(live, Answer::Deadline(completion), Outbox::default())?;
        Ok(completion)
    }
}

