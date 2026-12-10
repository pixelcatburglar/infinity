//! Claim lifecycle for transient NPC roots: one frozen claim per root
//! serializes every content-changing operation. Its reserved IDs, frozen
//! receipt and consequence plan survive commit-uncertainty so a later exact
//! proof finishes only the actor delta without re-running business work.

use super::*;

impl System {
    /// Claim one root for one frozen plan. The guard is constructed here
    /// inside the claiming actor turn, so a cancelled caller can never strand
    /// a claim without a Drop disposition.
    pub(crate) fn claim_npc_wreck(&mut self, expected: &NpcWreckIdentity, access: NpcWreckAccess,
        operation: NpcWreckOperation) -> NpcWreckLookup<NpcWreckGuard> {
        let root = expected.root;
        if self.structure_access_held(root) { return NpcWreckLookup::Busy(None); }
        {
            let Some(entry) = self.npc_wrecks.roots.get(&root) else { return NpcWreckLookup::Absent };
            if let Some(slot) = &entry.claim { return NpcWreckLookup::Busy(Some(slot.claim.clone())); }
            if entry.ball_departed { return NpcWreckLookup::Absent; }
            if expected.revision != entry.revision || expected.token != entry.token
                || !Arc::ptr_eq(&expected.incarnation, &self.npc_wrecks.incarnation)
                || !self.ball_token_current(expected.token) { return NpcWreckLookup::Denied; }
            if !self.npc_wreck_access_admit(&access, entry) { return NpcWreckLookup::Denied; }
            if !authority_matches(&access, &operation, entry) { return NpcWreckLookup::Denied; }
        }
        let Some(serial) = self.npc_wrecks.next_serial() else { return NpcWreckLookup::Busy(None) };
        let single;
        let take_items = match &operation {
            NpcWreckOperation::Take { item, quantity, .. } => { single = [(*item, *quantity)]; &single[..] }
            NpcWreckOperation::TakeMany { items, .. } => items.as_slice(),
            _ => &[],
        };
        let (taken, replacement, receipt, prepared) = match &operation {
            NpcWreckOperation::Take { character, destination, .. } | NpcWreckOperation::TakeMany { character, destination, .. } => {
                let items = take_items;
                if items.is_empty() || items.windows(2).any(|pair| pair[0].0 >= pair[1].0) { return NpcWreckLookup::Denied; }
                let entry = self.npc_wrecks.roots.get(&root).expect("admitted root");
                let mut taken = if items.len() == 1 { TakenSlices::Empty } else { TakenSlices::Many(Vec::with_capacity(items.len())) };
                for &(item, quantity) in items {
                    let Some(source) = entry.items.iter().find(|row| row.item_id == item) else { return NpcWreckLookup::Denied };
                    if quantity <= 0 || quantity > source.quantity { return NpcWreckLookup::Denied; }
                    let slice = Item { quantity, ..source.clone() };
                    match &mut taken {
                        TakenSlices::Empty => taken = TakenSlices::One(slice),
                        TakenSlices::Many(items) => items.push(slice),
                        TakenSlices::One(_) => unreachable!("single-slice take"),
                    }
                }
                let partials = items.iter().zip(taken.as_slice()).filter(|((id, _), row)|
                    entry.items.iter().any(|source| source.item_id == *id && source.quantity != row.quantity)).count();
                let Some(ids) = self.npc_wrecks.draw_ids(partials) else {
                    self.npc_wreck_ensure_ids();
                    return NpcWreckLookup::Busy(None);
                };
                let mut ids = ids.into_iter();
                for ((item, _), slice) in items.iter().zip(taken.as_mut_slice()) {
                    if self.npc_wrecks.roots[&root].items.iter().any(|source| source.item_id == *item && source.quantity != slice.quantity) {
                        slice.item_id = ids.next().expect("reserved partial slice");
                        slice.singleton = false;
                    }
                }
                // One canonical receipt proves this root's complete atomic write.
                let first = &taken.as_slice()[0];
                let receipt = NpcWreckReceipt::new("NpcLootTaken",
                    format!("{}/{}/{}/{}", root, items[0].0, expected.revision, serial),
                    GameEvent::ItemsMoved {
                        char_id: *character, item_id: first.item_id,
                        from_location_id: root, to_location_id: *destination, quantity: first.quantity,
                    });
                (taken, None, Some(receipt), true)
            }
            NpcWreckOperation::Salvage { event, .. } => {
                let valid = matches!(event, GameEvent::WreckSalvaged { wreck_id, .. } if *wreck_id == root);
                if !valid { return NpcWreckLookup::Denied; }
                let receipt = NpcWreckReceipt::new("WreckSalvaged", root.to_string(), event.clone());
                let has_items = self.npc_wrecks.roots.get(&root).is_some_and(|entry| !entry.items.is_empty());
                if !has_items { (TakenSlices::Empty, None, Some(receipt), true) } else {
                    match self.npc_wrecks.draw_ids(1) {
                        Some(ids) => match self.npc_wreck_replacement_ball(root, ids[0]) {
                            Some(ball) => (TakenSlices::Empty, Some(ball), Some(receipt), true),
                            // No SDE container type: a defined, never-executed
                            // refusal the caller treats as unavailable.
                            None => return NpcWreckLookup::Denied,
                        },
                        // Keep the frozen draw waiting for refill instead of
                        // re-rolling yields on the next attempt.
                        None => (TakenSlices::Empty, None, Some(receipt), false),
                    }
                }
            }
            NpcWreckOperation::Delete { items, .. } => {
                let valid = !items.is_empty() && items.iter().all(|&id| id == root
                    || self.npc_wrecks.roots.get(&root).is_some_and(|entry| entry.items.iter().any(|i| i.item_id == id)));
                if !valid { return NpcWreckLookup::Denied; }
                (TakenSlices::Empty, None, None, true)
            }
        };
        let plan = match &operation {
            // The frozen consequence binds to this claim at final actor
            // admission; a stale or unsafe take is refused before any delta.
            NpcWreckOperation::Take { character, .. } | NpcWreckOperation::TakeMany { character, .. } => {
                if matches!(&access, NpcWreckAccess::Deployable { .. }) {
                    if self.ball(match &access { NpcWreckAccess::Deployable { source, .. } => *source, _ => unreachable!() })
                        .is_none_or(|ball| ball.owner_id != *character) { return NpcWreckLookup::Denied; }
                    None
                } else {
                let corporation = match &access { NpcWreckAccess::Inventory(identity) => identity.corp_id, _ => 0 };
                let caller = self.loot_caller(*character, corporation);
                let entry = self.npc_wrecks.roots.get(&root).expect("admitted root");
                match self.loot_admission(entry, &caller, infinity_core::time::filetime_now()) {
                    Ok(plan) => plan,
                    // The final verdict travels the lookup channel verbatim:
                    // the service maps it once, never re-evaluates.
                    Err(error) => return NpcWreckLookup::Refused(error),
                }
                }
            }
            _ => None,
        };
        let claim = Arc::new(NpcWreckClaim {
            system: self.id, root, serial,
            expected: expected.clone(), access, operation, taken, replacement, receipt, plan, prepared,
        });
        let status = if prepared { NpcWreckClaimState::Claimed } else { NpcWreckClaimState::WaitingIds };
        if let Some(entry) = self.npc_wrecks.roots.get_mut(&root) {
            entry.claim = Some(ClaimSlot { claim: claim.clone(), status });
        }
        self.npc_wreck_ensure_ids();
        NpcWreckLookup::Ready(NpcWreckGuard::new(self.world.clone(), claim))
    }

    /// Resume a parked never-executed WaitingIds attempt after refill: the
    /// stored authority must equal the new request's, the frozen source must
    /// still hold, and only then are the missing IDs bound into a new claim.
    /// Claimed/Unknown roots never get a second writer.
    pub(crate) fn resume_npc_wreck(&mut self, claim: &Arc<NpcWreckClaim>, access: NpcWreckAccess) -> NpcWreckLookup<NpcWreckGuard> {
        let root = claim.root;
        {
            let Some(entry) = self.npc_wrecks.roots.get(&root) else { return NpcWreckLookup::Absent };
            let Some(slot) = &entry.claim else { return NpcWreckLookup::Absent };
            if !slot.claim.same_attempt(claim) { return NpcWreckLookup::Busy(Some(slot.claim.clone())); }
            if !matches!(slot.status, NpcWreckClaimState::WaitingIds) { return NpcWreckLookup::Busy(Some(slot.claim.clone())); }
            if !same_authority(&slot.claim.access, &access) { return NpcWreckLookup::Denied; }
            if entry.ball_departed || !self.ball_token_current(claim.expected.token) { return NpcWreckLookup::Absent; }
            if !self.npc_wreck_access_admit(&access, entry) { return NpcWreckLookup::Denied; }
        }
        let replacement = match &claim.operation {
            NpcWreckOperation::Salvage { .. }
                if self.npc_wrecks.roots.get(&root).is_some_and(|entry| !entry.items.is_empty()) => {
                let Some(ids) = self.npc_wrecks.draw_ids(1) else {
                    self.npc_wreck_ensure_ids();
                    return NpcWreckLookup::Busy(Some(claim.clone()));
                };
                match self.npc_wreck_replacement_ball(root, ids[0]) {
                    Some(ball) => Some(ball),
                    None => return NpcWreckLookup::Denied,
                }
            }
            _ => claim.replacement.clone(),
        };
        let completed = Arc::new(NpcWreckClaim {
            system: claim.system, root, serial: claim.serial,
            expected: claim.expected.clone(), access: access.clone(),
            operation: claim.operation.clone(), taken: claim.taken.clone(),
            replacement, receipt: match claim.receipt.as_ref() {
                Some(receipt) => Some(NpcWreckReceipt {
                    kind: receipt.kind, identity: receipt.identity.clone(),
                    ordinal: receipt.ordinal, event: receipt.event.clone(),
                }),
                None => None,
            },
            plan: claim.plan.clone(),
            prepared: true,
        });
        if let Some(entry) = self.npc_wrecks.roots.get_mut(&root) {
            if let Some(slot) = &mut entry.claim {
                slot.claim = completed.clone();
                slot.status = NpcWreckClaimState::Claimed;
            }
        }
        self.npc_wreck_ensure_ids();
        NpcWreckLookup::Ready(NpcWreckGuard::new(self.world.clone(), completed))
    }

    /// The replacement loose-loot container: smallest SDE cargo-container
    /// type at the claim-time sampled position (a tractor may have moved the
    /// wreck), the original recovery radius rule, no launcher link and no
    /// inherited name.
    fn npc_wreck_replacement_ball(&self, root: i64, id: i64) -> Option<Ball> {
        let sde = self.sde()?;
        let kind = sde.types.iter().filter(|t| t.group_id == Some(GROUP_CARGO_CONTAINER))
            .min_by_key(|t| t.type_id)?.type_id;
        let entry = self.npc_wrecks.roots.get(&root)?;
        let ball = self.sampled_ball(root)?;
        let radius = sde.types.get(kind).and_then(|t| t.radius).map(|radius| radius as f32).unwrap_or(ball.radius);
        Some(debris_ball(id, kind, entry.item.owner_id, ball.corp_id, ball.pos, radius, None, false, self.ms))
    }

    /// Settle one claim: Committed applies its frozen delta exactly once,
    /// RolledBack restores the unchanged list, Unknown keeps the root sealed.
    /// A mismatched epoch/serial/generation has no effect.
    pub(crate) fn finish_npc_wreck(&mut self, claim: &Arc<NpcWreckClaim>, outcome: NpcWreckDisposition) -> bool {
        let root = claim.root;
        {
            let Some(entry) = self.npc_wrecks.roots.get(&root) else { return false };
            let Some(slot) = &entry.claim else { return false };
            if !slot.claim.same_attempt(claim) { return false; }
        }
        match outcome {
            NpcWreckDisposition::Unknown => {
                if let Some(slot) = self.npc_wrecks.roots.get_mut(&root).and_then(|entry| entry.claim.as_mut()) {
                    slot.status = NpcWreckClaimState::Unknown;
                }
                true
            }
            NpcWreckDisposition::RolledBack => {
                let departed = self.npc_wrecks.roots.get(&root).is_some_and(|entry| entry.ball_departed);
                if let Some(entry) = self.npc_wrecks.roots.get_mut(&root) { entry.claim = None; }
                if departed { self.npc_wrecks.drop_root(root); }
                true
            }
            NpcWreckDisposition::Committed => {
                // Apply the stored claim: a caller may hold an older Arc of the
                // same frozen attempt (for example the unparked preimage), so
                // the registered claim is authoritative.
                let Some(stored) = self.npc_wrecks.roots.get_mut(&root)
                    .and_then(|entry| entry.claim.take().map(|slot| slot.claim))
                else { return false };
                match &stored.operation {
                    // The frozen consequence publishes after the operation's
                    // real delta but before its visible notices: each apply
                    // carries the plan through that interior point exactly once.
                    NpcWreckOperation::Take { .. } | NpcWreckOperation::TakeMany { .. } => self.npc_wreck_apply_take(&stored, stored.plan.as_ref()),
                    NpcWreckOperation::Salvage { .. } => self.npc_wreck_apply_salvage(&stored, stored.plan.as_ref()),
                    NpcWreckOperation::Delete { items, .. } => self.npc_wreck_apply_delete(root, items),
                }
                true
            }
        }
    }

    /// Read-only status of the registered claim slot for this exact attempt:
    /// the root and a slot must exist, the passed Arc must name the same
    /// frozen attempt, and the stored incarnation, ball token and revision
    /// must still match the entry. A departed-ball tombstone keeps proving
    /// identity through its stored token.
    pub(crate) fn npc_wreck_claim_status(&self, claim: &Arc<NpcWreckClaim>) -> Option<NpcWreckClaimState> {
        let entry = self.npc_wrecks.roots.get(&claim.root)?;
        let slot = entry.claim.as_ref()?;
        if !slot.claim.same_attempt(claim)
            || !Arc::ptr_eq(&slot.claim.expected.incarnation, &self.npc_wrecks.incarnation)
            || slot.claim.expected.token != entry.token
            || slot.claim.expected.revision != entry.revision { return None; }
        Some(slot.status)
    }

    /// Terminate a never-executed WaitingIds attempt: only while the
    /// registered slot still holds the same unprepared claim may it roll
    /// back, so a stale Arc of an already-resumed attempt can never release
    /// the active writer.
    pub(crate) fn cancel_waiting_npc_wreck(&mut self, claim: &Arc<NpcWreckClaim>) -> bool {
        if self.npc_wreck_claim_status(claim) != Some(NpcWreckClaimState::WaitingIds) { return false; }
        if self.npc_wrecks.roots.get(&claim.root)
            .and_then(|entry| entry.claim.as_ref()).is_some_and(|slot| slot.claim.prepared()) { return false; }
        self.finish_npc_wreck(claim, NpcWreckDisposition::RolledBack)
    }
}
