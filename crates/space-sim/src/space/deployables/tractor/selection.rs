//! Sampled nearest-target and CW2 authority for automatic tractors. Uses the
//! already admitted source law and root slim rights, never a synthetic pilot
//! or safety downgrade. Biomass collection requires a real persistent root.
use super::*;
use {infinity_storage::dao::items::loot_rights::LootRights, crate::services::crimewatch::loot};
use crate::space::combat::law::{LawSlot, OwnerKind};
use infinity_core::consts::{GROUP_BIOMASS, GROUP_WRECK, CARGO_CONTAINER_GROUPS};

impl System {
    pub(crate) fn automatic_tractor_gap(&self, source: i64, target: i64) -> Option<f64> {
        let (a, b) = (self.ball(source)?, self.ball(target)?);
        let gap = crate::space::dist(self.sample_position(source)?, self.sample_position(target)?) - f64::from(a.radius) - f64::from(b.radius);
        gap.is_finite().then_some(gap)
    }

    pub(crate) fn automatic_tractor_entitled(&self, source: i64, target: i64) -> bool {
        let Some(row) = self.deployable(source) else { return false };
        let Some(tractor) = &row.tractor else { return false };
        let (Some(a), Some(b), Some(sde)) = (self.ball(source), self.ball(target), self.sde()) else { return false };
        if !self.same_bubble(source, target) || b.cloak != 0 || b.mode == crate::space::MODE_WARP
            || (!b.free && b.mode != crate::space::MODE_RIGID) { return false; }
        let Some(group) = sde.types.get(b.type_id).and_then(|ty| ty.group_id) else { return false };
        if tractor.family == TargetFamily::Corpse {
            return group == GROUP_BIOMASS && self.persistent_generation(target).is_some()
                && b.slim.iter().any(|(key, value)| *key == "isCorpse" && *value == marshal::Value::Bool(true));
        }
        if group != GROUP_WRECK && !CARGO_CONTAINER_GROUPS.contains(&group) { return false; }
        let Some(record) = self.actor_combat.get(&source) else { return false };
        let LawSlot::Current { inputs, .. } = &record.law else { return false };
        let OwnerKind::Character { character, corporation, alliance, friendly_fire, .. } = &inputs.owner else { return false };
        if *character != a.owner_id { return false; }
        let caller = loot::LootCaller {
            character: *character,
            corporation: if sde.npc_corporations.get(*corporation).is_none() { *corporation } else { 0 },
            fleet: crate::services::fleets::loot_fleet(*character),
        };
        let rights = b.slim.iter().find(|(key, _)| *key == "lootRights").and_then(|(_, value)| value.items()).and_then(|parts| {
            if parts.len() != 4 { return None; }
            Some(LootRights { owner: parts[0].as_int()?, corporation: parts[1].as_int(), fleet: parts[2].as_int(), abandoned: parts[3] == marshal::Value::Bool(true) })
        });
        if loot::has_rights(&caller, b.owner_id, rights.as_ref(), false) { return true; }
        let now = infinity_core::time::filetime_now();
        let orgs = loot::LootOrgs { owner_corporation: b.corp_id, friendly_fire_legal: friendly_fire.effective(now),
            at_war: inputs.wars.iter().any(|war| war.starts_at < now && war.finishes_at.is_none_or(|end| end > now)
                && loot::war_crosses(war.declared_by, war.against, *corporation, *alliance, b.corp_id, (b.alliance_id > 0).then_some(b.alliance_id))) };
        let security = sde.map.system(self.id).and_then(|system| system.security).unwrap_or(0.0);
        loot::has_rights(&caller, b.owner_id, rights.as_ref(), loot::freely_attackable(b.owner_id, &caller, &orgs, security, loot::resident_security(b.owner_id), now))
    }

    pub(super) fn select_automatic_tractor_target(&self, source: i64) -> Option<(i64, BallToken)> {
        let tractor = self.deployable(source)?.tractor.as_ref()?;
        self.balls().filter_map(|ball| {
            if ball.id == source || !self.tractor_available(ball.id) || !self.automatic_tractor_entitled(source, ball.id) { return None; }
            let token = self.ball_token(ball.id)?;
            if tractor.completed.contains(&token) { return None; }
            let gap = self.automatic_tractor_gap(source, ball.id)?;
            if gap > tractor.definition.max_range_m { return None; }
            let empty = ball.slim.iter().any(|(key, value)| *key == "isEmpty" && *value == marshal::Value::Bool(true));
            let wreck = self.sde()?.types.get(ball.type_id)?.group_id == Some(GROUP_WRECK);
            if tractor.family == TargetFamily::Loot && empty && (!wreck || gap <= tractor.definition.deploy.access_range_m) { return None; }
            Some((gap, ball.id, token))
        }).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_, id, token)| (id, token))
    }
}
