//! Retained mining counters and reserved natural-warp terminals in the existing
//! actor checkpoint. No client state, timer, SQL or Lua is consulted here.
//! Capacity shares the combat fact budget; admission precedes the irreversible
//! action, and sealed rows are released only by the ordinary checkpoint ACK.
use std::collections::HashMap;
use super::{CombatFacts, Refusal};
use crate::lua::events::GameEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key { Mining(i64, i64, i64), Warp(u64) }
#[derive(Clone)]
pub(super) struct Row {
    pub key: Key,
    pub cycles: i64,
    pub activations: i64,
    pub at: i64,
    pub warp: Option<GameEvent>,
    pub site: Option<i64>,
    pub reservations: usize,
}
#[derive(Default)]
pub(super) struct Store { pub rows: HashMap<Key, Row>, next_warp: u64 }

impl CombatFacts {
    fn admit_retained(&mut self, key: Key) -> Result<(), Refusal> {
        if self.mining.rows.contains_key(&key) { return Ok(()); }
        if self.is_full() { return Err(Refusal::Full); }
        self.mining.rows.insert(key, Row { key, cycles: 0, activations: 0, at: 0, warp: None, site: None, reservations: 0 });
        self.live_key_count += 1;
        Ok(())
    }
    fn mining_key(&mut self, character: i64, ship: i64, module: i64) -> Result<Key, Refusal> {
        let key = Key::Mining(character, ship, module);
        self.admit_retained(key)?;
        Ok(key)
    }
}

impl crate::space::System {
    /// Admission reserves capacity before extraction starts; the lifecycle owns
    /// the single completion call, so rejected or interrupted cycles add nothing.
    pub(crate) fn reserve_mining_fact(&mut self, character: i64, ship: i64, module: i64) -> Result<(), Refusal> {
        self.ensure_combat_facts();
        let facts = self.combat_facts.as_mut().ok_or(Refusal::Busy)?;
        let key = facts.mining_key(character, ship, module)?;
        facts.mining.rows.get_mut(&key).expect("reserved mining").reservations += 1;
        Ok(())
    }
    pub(crate) fn record_mining_fact(&mut self, character: i64, ship: i64, module: i64, activation: bool, successful: bool, at: i64) {
        let facts = self.combat_facts.as_mut().expect("mining fact admitted");
        let key = Key::Mining(character, ship, module);
        let row = facts.mining.rows.get_mut(&key).expect("mining fact reserved");
        row.reservations -= 1;
        if successful {
            if row.at == 0 { facts.dirty_unsealed_keys += 1; }
            if activation { row.activations += 1; } else { row.cycles += 1; }
            row.at = at;
        } else if row.at == 0 && row.reservations == 0 {
            facts.mining.rows.remove(&key);
            facts.live_key_count -= 1;
        }
    }
    pub(crate) fn reserve_warp_completed(&mut self, character: i64, ship: i64, ship_type: i32) -> Result<u64, Refusal> {
        self.ensure_combat_facts();
        let system = self.system_id();
        let ball = self.ball(ship).ok_or(Refusal::Invalid)?;
        if character <= 0 || ship <= 0 || ship_type <= 0 || system <= 0
            || ball.char_id != Some(character) || ball.type_id != ship_type { return Err(Refusal::Invalid); }
        let context = infinity_service::facts::FactContext {
            corporation_id: (ball.corp_id > 0).then_some(ball.corp_id),
            alliance_id: (ball.alliance_id > 0).then_some(ball.alliance_id),
            faction_id: None, ship_id: Some(ship), ship_type_id: Some(ship_type),
            system_id: Some(system), station_id: None, origin: infinity_service::facts::FactOrigin::Natural,
        };
        let facts = self.combat_facts.as_mut().ok_or(Refusal::Busy)?;
        let token = facts.mining.next_warp;
        facts.mining.next_warp = token.checked_add(1).ok_or(Refusal::Overflow)?;
        facts.admit_retained(Key::Warp(token))?;
        facts.mining.rows.get_mut(&Key::Warp(token)).expect("reserved warp").warp = Some(GameEvent::WarpCompleted {
            char_id: character, ship_id: ship, ship_type_id: ship_type, system_id: system, occurred_at: 0, context,
        });
        Ok(token)
    }
    pub(crate) fn record_warp_completed(&mut self, token: u64, at: i64) {
        let facts = self.combat_facts.as_mut().expect("warp fact admitted");
        let row = facts.mining.rows.get_mut(&Key::Warp(token)).expect("warp fact reserved");
        if row.at != 0 { return; }
        let Some(GameEvent::WarpCompleted { occurred_at, .. }) = row.warp.as_mut() else { unreachable!() };
        *occurred_at = at;
        row.at = at;
        facts.dirty_unsealed_keys += 1;
    }
    /// The site's identity comes from this same warp's admitted arrival metadata,
    /// not from the once-only scene callback shared by fleet members.
    pub(crate) fn record_distribution_site_entered(&mut self, token: u64, site_id: i64) {
        let facts = self.combat_facts.as_mut().expect("warp fact admitted");
        let row = facts.mining.rows.get_mut(&Key::Warp(token)).expect("warp fact reserved");
        row.site = Some(site_id);
    }
    pub(crate) fn cancel_warp_completed(&mut self, token: u64) {
        let Some(facts) = self.combat_facts.as_mut() else { return };
        let key = Key::Warp(token);
        if facts.mining.rows.get(&key).is_some_and(|row| row.at == 0) {
            facts.mining.rows.remove(&key);
            facts.live_key_count -= 1;
        }
    }
}
