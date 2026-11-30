//! Ordinary Jettison and physical cargo-container transfers, including secure boxes.
//! `invItemFunctions.Jettison` returns original input IDs in two collections;
//! `eveMisc.LaunchFromShip` consumes per-source Drop results. Persistent roots
//! share `game.space_item_state`, loot rights and the deployable expiry owner.
//! Independent wreck/container release preserves custody and uses the same
//! roots, with shared ship assembly and persistent unpiloted publication.
//! Secure passwords share the inventory authority; anchoring shares the
//! deployable phase owner. Audit-log containers and corporation launch are excluded.
//! GM `/jetcan` shares session admission and the launch transaction, selecting
//! only ordinary cargo and leaving the player's creation cooldown untouched.
use infinity_core::consts::*;
use {crate::{client::Client, space::Ball}, infinity_storage::dao::{characters::selection, items::loading::Item}}; use infinity_service::call::{Call, CallError, db_err, notify_error}; use infinity_service::identity::Identity;

pub(in crate::services) mod launch;
pub(super) mod scoop;
pub(super) mod release;

/// Ordinary fixed-deadline roots in the existing deployable lifecycle.
pub(crate) const KIND_JETCAN: &str = "jettison_container";
/// A reusable physical box, distinct from non-scoopable jetcans.
pub(crate) const KIND_PHYSICAL: &str = "ordinary_container";
/// Client inventorycommon/const.py `flagStructureFuel`.
const FLAG_STRUCTURE_FUEL: i32 = 172;
/// Client inventorycommon/const.py `typeHangarContainer`, in `nonScoopableTypes`.
pub(in crate::services) const TYPE_HANGAR_CONTAINER: i32 = 41567;
/// Client inventorycommon/const.py `jettisonableFlags`.
const SOURCE_FLAGS: &[i32] = &[FLAG_CARGO, FLAG_GENERAL_MINING_HOLD, FLAG_SPECIALIZED_MINERAL_HOLD,
    FLAG_SPECIALIZED_AMMO_HOLD, FLAG_SPECIALIZED_PLANETARY_COMMODITIES_HOLD, FLAG_SPECIAL_ASTEROID_HOLD,
    FLAG_SPECIALIZED_GAS_HOLD, FLAG_SPECIALIZED_ICE_HOLD, FLAG_STRUCTURE_FUEL, FLAG_COLONY_RESOURCES_HOLD,
    FLAG_EXPEDITION_HOLD, FLAG_SPECIALIZED_FILAMENT_HOLD];

pub(crate) fn container_kind(kind: &str) -> bool {
    matches!(kind, super::deployables::KIND_DEPOT_CONTAINER | KIND_JETCAN | KIND_PHYSICAL)
}

pub(crate) fn physical_type(sde: &infinity_sde::Sde, type_id: i32) -> bool {
    !matches!(type_id, TYPE_CARGO_CONTAINER | TYPE_PLASTIC_WRAP | TYPE_HANGAR_CONTAINER
        | crate::services::crimewatch::loot::TYPE_PLANETARY_LAUNCH_CONTAINER)
        && sde.types.get(type_id).is_some_and(|ty|
            matches!(ty.group_id, Some(GROUP_CARGO_CONTAINER | GROUP_FREIGHT_CONTAINER | GROUP_SECURE_CARGO_CONTAINER))
                && (ty.group_id == Some(GROUP_SECURE_CARGO_CONTAINER)
                    || !ty.effects().iter().any(|effect| effect.effect_id == dogma::EFFECT_ANCHOR_DROP)))
}

fn allowed(sde: &infinity_sde::Sde, item: &Item, character: i64, ship: i64) -> bool {
    item.owner_id == character && item.location_id == ship && SOURCE_FLAGS.contains(&item.flag_id)
        && item.quantity > 0 && (!item.singleton || item.quantity == 1)
        && item.category_id != i64::from(CATEGORY_SHIP)
        && sde.space_components.depot(item.type_id).is_none()
        && item.type_id != TYPE_PLASTIC_WRAP && sde.is_tradable(item.type_id)
        && item.group_id != i64::from(GROUP_AUDIT_LOG_SECURE_CONTAINER)
        && (crate::services::inventory::secure::secure_type(sde, item.type_id)
            || !sde.types.effects(item.type_id).iter().any(|effect| effect.effect_id == dogma::EFFECT_ANCHOR_DROP))
}

fn refused() -> CallError { notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

#[derive(Clone)]
struct Current {
    identity: Identity,
    system: i64,
    ship: i64,
    user: i64,
    expected: infinity_core::session::OnlineSession,
    ball: Ball,
}

impl Current {
    async fn capture(c: &Client, call: &Call<'_>) -> Result<Self, CallError> {
        let (station, system) = crate::services::current_location_binding(c, call).ok_or_else(refused)?;
        if station.is_some() { return Err(refused()); }
        Self::in_system(c, system).await
    }

    async fn session(c: &Client) -> Result<Self, CallError> {
        Self::admit(c, Identity::from_session(&c.session)).await
    }

    async fn in_system(c: &Client, system: i64) -> Result<Self, CallError> {
        Self::admit(c, Identity { system_id: Some(system), ..Identity::from_session(&c.session) }).await
    }

    async fn admit(c: &Client, identity: Identity) -> Result<Self, CallError> {
        if identity.station_id.is_some() { return Err(refused()); }
        let system = identity.system_id.filter(|id| *id > 0).ok_or_else(refused)?;
        let character = identity.char_id;
        let ship = identity.ship_id.filter(|id| *id > 0).ok_or_else(refused)?;
        let expected = c.world.online_session(character).ok_or_else(refused)?;
        if character <= 0 || expected.character_id != character || expected.user_id != Some(c.login.user_id)
            || expected.session_id != c.session.sid || expected.ship_id != Some(ship)
            || expected.system_id != Some(system) || expected.station_id.is_some() { return Err(refused()); }
        let session = expected.clone();
        let ball = c.world.with(system, move |s| {
            if !s.combat_session_current(character, Some(&session)) { return Err(refused()); }
            let (ball, _) = s.authorize_own_hull(character, ship).map_err(|_| refused())?;
            if ball.mode == crate::space::MODE_WARP || ball.cloak != 0 || !ball.pos.iter().all(|v| v.is_finite()) { return Err(refused()); }
            Ok(ball)
        }).await.ok_or_else(refused)??;
        Ok(Self { identity, system, ship, user: c.login.user_id, expected, ball })
    }

    async fn guard(&self, tx: &crate::db::Transaction<'_>) -> Result<(), CallError> {
        if !infinity_storage::dao::items::boarding::guard_current(tx, self.identity.char_id, self.user, self.ship, self.system, self.ball.type_id).await.map_err(db_err)? {
            return Err(refused());
        }
        let selected = selection::selected(tx, self.identity.char_id, self.user).await.map_err(db_err)?.ok_or_else(refused)?;
        if selected.corporation_id != self.identity.corp_id { return Err(refused()); }
        Ok(())
    }
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
