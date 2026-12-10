//! Mixed loot abandonment admission and publication. The existing scene-access
//! reservation pins the pilot and every root until the durable transaction ends;
//! transient claim/mutation admission respects that same reservation. No durable
//! inventory, transaction proofs or recovery state are introduced here.
use super::*;
use infinity_core::session::OnlineSession;
use std::sync::Weak;

pub(crate) struct AbandonRoot {
    pub id: i64,
    pub type_id: i32,
    pub owner: i64,
    pub transient: bool,
    pub orgs: Option<loot::LootOrgs>,
    token: BallToken,
    revision: Option<i64>,
}

/// A finite operation's existing scene reservations, released on every exit.
pub(crate) struct AbandonBatch {
    world: Weak<World>,
    system: i64,
    identity: Identity,
    session: OnlineSession,
    pilot: BallToken,
    token: u64,
    pub roots: Vec<AbandonRoot>,
}
impl Drop for AbandonBatch {
    fn drop(&mut self) {
        let Some(world) = self.world.upgrade() else { return; };
        let (ship, token) = (self.identity.ship_id, self.token);
        let ids: Vec<_> = self.roots.iter().map(|root| root.id).chain(ship).collect();
        world.post(self.system, move |s| {
            for id in ids {
                if s.structure_access.get(&id) == Some(&token) { s.structure_access.remove(&id); }
            }
        });
    }
}
impl AbandonBatch {
    /// Revalidate the whole authority in one actor turn, never root by root.
    pub(crate) fn current(&self, s: &System) -> bool {
        s.id == self.system && s.ball_token_current(self.pilot)
            && s.registry.online_session(self.identity.char_id).as_ref() == Some(&self.session)
            && s.pilot_ball(self.identity.char_id).is_some_and(|ball| Some(ball.id) == self.identity.ship_id
                && ball.owner_id == self.identity.char_id && ball.char_id == Some(self.identity.char_id)
                && ball.corp_id == self.identity.corp_id && ball.cloak == 0 && ball.mode != crate::space::MODE_WARP)
            && self.identity.ship_id.is_some_and(|ship| s.combat_phase(ship) == Some(crate::space::combat::CombatPhase::Live))
            && self.identity.ship_id.is_some_and(|ship| s.structure_access.get(&ship) == Some(&self.token))
            && self.roots.iter().all(|root| {
                s.structure_access.get(&root.id) == Some(&self.token) && s.ball_token_current(root.token)
                    && s.visible_to(self.identity.char_id, root.id)
                    && s.ball(root.id).is_some_and(|ball| ball.type_id == root.type_id && ball.owner_id == root.owner)
                    && match root.revision {
                        Some(revision) => s.npc_wrecks.roots.get(&root.id).is_some_and(|entry|
                            entry.revision == revision && entry.claim.is_none() && !entry.ball_departed),
                        None => !s.npc_wrecks.roots.contains_key(&root.id),
                    }
            })
    }

    /// Reservations keep the admitted roots intact until this post-COMMIT turn.
    /// The transient delta and all slim changes are published together.
    pub(crate) fn publish(&self, s: &mut System, persistent: Vec<(i64, LootRights)>) {
        for root in &self.roots {
            if !root.transient { continue; }
            let entry = s.npc_wrecks.roots.get_mut(&root.id).expect("reserved transient loot root");
            if entry.rights.abandoned { continue; }
            entry.rights.abandoned = true;
            entry.revision = entry.revision.saturating_add(1);
            let rights = entry.rights;
            s.publish_slim_field(root.id, "lootRights", Some(loot::rights_value(&rights)));
        }
        for (id, rights) in persistent {
            s.publish_slim_field(id, "lootRights", Some(loot::rights_value(&rights)));
        }
    }
}
impl System {
    /// Validate every target before reserving anything. A transient refusal can
    /// never fall back to durable inventory, and a busy set changes no rights.
    pub(crate) fn reserve_loot_abandon(&mut self, identity: Identity, expected_session: i64, ids: &[i64]) -> Result<AbandonBatch, CallError> {
        if identity.station_id.is_some() || identity.system_id != Some(self.id) { return Err(denied()); }
        let ship = identity.ship_id.ok_or_else(denied)?;
        let pilot = self.pilot_ball(identity.char_id).ok_or_else(denied)?;
        if pilot.id != ship || pilot.char_id != Some(identity.char_id) || pilot.owner_id != identity.char_id
            || pilot.corp_id != identity.corp_id || pilot.mode == crate::space::MODE_WARP || pilot.cloak != 0 {
            return Err(denied());
        }
        let session = self.registry.online_session(identity.char_id).ok_or_else(denied)?;
        if session.session_id != expected_session || session.ship_id != Some(ship) || session.station_id.is_some()
            || session.system_id != Some(self.id) || session.corporation_id != Some(identity.corp_id) { return Err(denied()); }
        if self.structure_access_held(ship) { return Err(busy()); }
        if self.combat_phase(ship) != Some(crate::space::combat::CombatPhase::Live) { return Err(busy()); }
        let pilot = self.capture_ball(ship).ok_or_else(denied)?;
        let caller = self.loot_caller(identity.char_id, identity.corp_id);
        let now = infinity_core::time::filetime_now();
        let security = self.sde().ok_or_else(denied)?
            .map.system(self.id).and_then(|row| row.security).unwrap_or(0.0);
        let mut roots = Vec::with_capacity(ids.len());
        for &id in ids {
            if id == ship || !self.visible_to(identity.char_id, id) { return Err(denied()); }
            if self.structure_access_held(id) { return Err(busy()); }
            if self.deployable(id).is_some_and(|row| row.lifecycle_owned() || row.current.expires_at <= now) { return Err(busy()); }
            let (type_id, owner) = {
                let ball = self.ball(id).ok_or_else(denied)?;
                (ball.type_id, ball.owner_id)
            };
            let group = self.sde().ok_or_else(denied)?
                .types.get(type_id).and_then(|ty| ty.group_id).unwrap_or(0);
            if !loot::is_loot_root_group(group) || type_id == loot::TYPE_PLANETARY_LAUNCH_CONTAINER { return Err(denied()); }
            let (transient, revision, transient_rights) = match self.npc_wrecks.roots.get(&id) {
                Some(entry) => {
                    if entry.claim.is_some() { return Err(busy()); }
                    if entry.ball_departed { return Err(denied()); }
                    (true, Some(entry.revision), Some((entry.item.owner_id, entry.rights)))
                }
                None => (false, None, None),
            };
            // Durable metadata is read only under the transaction's root locks,
            // so capture law facts now and use them only if that verdict needs them.
            let orgs = self.loot_orgs(identity.char_id, id, now).ok();
            if let Some((entry_owner, rights)) = transient_rights {
                if !loot::has_rights(&caller, entry_owner, Some(&rights), false) {
                    let orgs = orgs.as_ref().ok_or_else(busy)?;
                    let freely = loot::freely_attackable(entry_owner, &caller, orgs, security,
                        loot::resident_security(entry_owner), now);
                    if !loot::has_rights(&caller, entry_owner, Some(&rights), freely) { return Err(denied()); }
                }
            }
            let token = self.capture_ball(id).ok_or_else(denied)?;
            roots.push(AbandonRoot { id, type_id, owner, transient, orgs, token, revision });
        }
        let token = crate::space::targeting::next_generation();
        for id in ids.iter().copied().chain(std::iter::once(ship)) { self.structure_access.insert(id, token); }
        Ok(AbandonBatch { world: self.world.clone(), system: self.id, identity, session, pilot, token, roots })
    }
}
