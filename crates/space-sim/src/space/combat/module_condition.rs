//! Actor-owned dirty module condition alongside the single resident Fit.
//! Damage and burnout use the ship's existing snapshot gate; SQL and business
//! transactions remain outside the actor. Bank identities belong to Fit.
use super::{CombatPhase, System};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Capture {
    pub generation: u64,
    pub revision: u64,
    pub row: infinity_storage::dao::items::dogma::module_condition::Write,
}

#[derive(Default)]
pub(crate) struct Resident {
    pub dirty: HashMap<i64, Capture>,
}


impl super::ActorCombatRecord {
    /// Prepared boundary fits can predate the final freeze. Carry clean live
    /// readouts too; revision zero transfers without requesting a SQL rewrite.
    pub(super) fn module_snapshot(&self, ship: i64, owner: i64) -> Vec<Capture> {
        use infinity_core::consts::dogma::ATTR_HULL_DAMAGE;
        use infinity_dogma::Key;
        let mut rows: Vec<_> = self.fit.dogma.fitted_modules().filter_map(|(module, type_id)| {
            if let Some(capture) = self.modules.dirty.get(&module) { return Some(capture.clone()); }
            Some(Capture { generation: self.membership_generation, revision: 0,
                row: infinity_storage::dao::items::dogma::module_condition::Write {
                    ship, owner, module, type_id, flag: self.fit.module_flag(module)?,
                    damage: self.fit.dogma.value(Key::Module(module), ATTR_HULL_DAMAGE),
                    offline: !self.fit.dogma.module_state(module)?.0,
                },
            })
        }).collect();
        rows.sort_unstable_by_key(|capture| capture.row.module);
        rows
    }
}

impl System {
    pub(crate) fn capture_module_conditions(&self, ships: &[i64]) -> Vec<Capture> {
        let mut rows: Vec<_> = self.actor_combat.iter()
            .filter(|(ship, _)| ships.is_empty() || ships.contains(ship))
            .flat_map(|(_, record)| record.modules.dirty.values().cloned()).collect();
        rows.sort_unstable_by_key(|capture| capture.row.module);
        rows
    }

    pub(crate) fn acknowledge_module_conditions(&mut self, saved: &[Capture]) {
        for capture in saved {
            let Some(record) = self.actor_combat.get_mut(&capture.row.ship) else { continue };
            if record.membership_generation == capture.generation
                && record.modules.dirty.get(&capture.row.module) == Some(capture) {
                record.modules.dirty.remove(&capture.row.module);
            }
        }
    }

}

impl System {
    pub(crate) fn publish_bank_identity(&mut self, ship: i64, owner: i64, generation: u64, rows: Vec<(i64, i64)>) -> bool {
        if self.persistent_generation(ship) != Some(generation)
            || !self.pilot_ball(owner).is_some_and(|ball| ball.id == ship && ball.owner_id == owner) { return false; }
        let Some(record) = self.actor_combat.get_mut(&ship) else { return false };
        if record.membership_generation != generation || record.phase != CombatPhase::Live { return false; }
        record.fit.replace_banks(&rows);
        true
    }


    pub(crate) fn apply_module_heat(&mut self, ship: i64, owner: i64, membership: Option<u64>,
        mut sources: Vec<crate::services::effects::heat::SourceSnapshot>,
    ) -> Result<(), infinity_service::call::CallError> {
        use crate::services::{effects::heat, fit::{attributes::CommittedFitting}}; use infinity_service::call::CallError;
        use infinity_dogma::Key;
        use infinity_core::consts::dogma::ATTR_HULL_DAMAGE;
        let stale = || CallError::Internal(anyhow::anyhow!("heat damage context changed"));
        if self.combat_membership_generation(ship) != membership
            || self.combat_phase(ship) != Some(CombatPhase::Live)
            || self.ball(ship).and_then(|ball| ball.char_id) != Some(owner) { return Err(stale()); }
        let mut accepted = 0;
        for index in 0..sources.len() {
            match heat::damage_disposition(self, ship, owner, &sources[index]) {
                heat::DamageDisposition::Apply => {
                    sources.swap(accepted, index);
                    accepted += 1;
                }
                heat::DamageDisposition::ResetCovered => {}
                heat::DamageDisposition::Stale => return Err(stale()),
            }
        }
        sources.truncate(accepted);
        if sources.is_empty() { return Ok(()); }
        sources.sort_unstable_by_key(|source| source.module);
        let (mut damage, total) = self.with_combat_fit(ship, |fit, _, _| heat::damage::candidates(fit)).ok_or_else(stale)?;
        if sources.iter().any(|source| !damage.iter().any(|entry| entry.0 == source.module && entry.1 == source.flag)) {
            return Err(stale());
        }
        let rolls = heat::damage::rolls(&sources, &damage);
        heat::damage::accumulate(&sources, &mut damage, &rolls, total)?;
        let changed: Vec<_> = damage.into_iter().filter(|entry| entry.2.is_some_and(|old| old.value != entry.3)).collect();
        if changed.is_empty() { return Ok(()); }
        let generation = membership.ok_or_else(stale)?;
        let patch = CommittedFitting::overridden_attributes(changed.iter()
            .map(|entry| (Key::Module(entry.0), ATTR_HULL_DAMAGE, Some(entry.3))).collect());
        if !self.publish_fitting(ship, owner, generation, patch, Vec::new()) { return Err(stale()); }
        let mut notices = Vec::new();
        for (module, flag, old, damage, hp) in changed {
            let offline = damage >= hp;
            if offline { self.burnout_module(ship, owner, module); }
            let record = self.actor_combat.get_mut(&ship).ok_or_else(stale)?;
            let type_id = record.fit.dogma.fitted_modules().find(|entry| entry.0 == module).map(|entry| entry.1).ok_or_else(stale)?;
            record.modules.dirty.insert(module, Capture {
                generation, revision: crate::space::targeting::next_generation(),
                row: infinity_storage::dao::items::dogma::module_condition::Write { ship, owner, module, type_id, flag, damage, offline },
            });
            notices.push(infinity_service::notifications::attribute_change(owner, marshal::Value::Int(module), ATTR_HULL_DAMAGE,
                marshal::Value::Float(damage), marshal::Value::Float(old.map_or(0.0, |old| old.value))));
        }
        self.notify_pilot(owner, "OnModuleAttributeChanges", vec![marshal::Value::list(notices)]);
        Ok(())
    }

    fn burnout_module(&mut self, ship: i64, owner: i64, module: i64) {
        use crate::services::effects::{active_cycle, heat, lifecycle};
        let members = self.actor_combat.get(&ship).and_then(|record| record.fit.bank_members(module))
            .unwrap_or_else(|| vec![module]);
        let master = members[0];
        let generation = lifecycle::activation_generation(master, owner);
        if let Some(generation) = generation {
            lifecycle::force_inactive(master, &generation);
            for member in &members {
                self.fitted_module_active(ship, *member, false);
                self.remove_projection(crate::services::effects::projection::ProjectionSource::Module(*member));
            }
            active_cycle::finish_module(self, ship, master);
            self.retire_fx_activation(crate::services::effects::projection::ProjectionSource::Module(master), &generation);
        }
        let cleanup = heat::detach_for_fitting(ship, self.id, &members);
        heat::apply_fitting_cleanup(self, cleanup, false);
        let bank = self.actor_combat.get_mut(&ship).and_then(|record| {
            record.fit.dissolve_bank(module).then(|| record.fit.bank_rows())
        });
        if let Some(rows) = bank {
            self.notify_pilot(owner, "OnWeaponBanksChanged", vec![marshal::Value::Int(ship),
                crate::services::combat::banks::wire_rows(rows)]);
        }
        self.fitted_module_online(ship, module, false);
        heat::damage::notify_offline(self, ship, owner, module);
    }
}
