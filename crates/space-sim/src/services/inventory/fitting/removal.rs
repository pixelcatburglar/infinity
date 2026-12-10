//! Removing one fitted module to a destination: bank membership, online
//! transition, loaded-charge deposit and the guarded move, in the order the
//! single-item unfit in movement.rs uses. Shared by StripFitting (every
//! ordinary slot) and FitFitting (one displaced slot).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use infinity_core::consts::dogma::EFFECT_ONLINE;
use infinity_core::messages;
use infinity_storage::dao::items::loading::Item;
use infinity_storage::dao::items::parent_locks::{LockRequest, LockedItems};
use infinity_storage::Executor;
use crate::db::outbox::Outbox;
use infinity_sde::Sde;
use crate::services::{combat, items::DepositPreparation}; use infinity_service::call::{notify_error, CallError};
use crate::services::effects::online::{self, OnlineFences, OnlinePolicy};
use super::super::destination::{Custody, Destination};
use super::super::movement::{move_core, MoveEffect};

/// Merge-candidate preparations for charge unloads into one destination,
/// partitioned by exact charge type and optional binding owner.
pub(in crate::services::inventory) struct ChargeDeposits {
    preps: BTreeMap<(i32, Option<i64>), DepositPreparation>,
}

impl ChargeDeposits {
    /// Capture one merge candidate per charge identity, destination fixed.
    /// `types` contains the distinct loaded type/binding pairs.
    pub(in crate::services::inventory) async fn capture(
        tx: &(impl Executor + ?Sized), sde: &Sde, destination: &Destination, types: &BTreeSet<(i32, Option<i64>)>,
    ) -> Result<Self, CallError> {
        let mut preps = BTreeMap::new();
        for &(type_id, binding_owner) in types {
            preps.insert((type_id, binding_owner), DepositPreparation::capture(tx, sde, destination, type_id, binding_owner).await?);
        }
        Ok(Self { preps })
    }

    /// Merge-candidate lock requests for the caller's lock set.
    pub(super) fn requests(&self) -> impl Iterator<Item = LockRequest> + '_ {
        self.preps.values().filter_map(|prep| prep.candidate_request())
    }

    /// Optional merge rows not already strictly locked.
    pub(super) fn optional_ids(&self, strict: &BTreeSet<i64>) -> Vec<i64> {
        self.preps.values().filter_map(|prep| prep.candidate_id())
            .filter(|id| !strict.contains(id)).collect()
    }

    /// The captured merge candidate for one exact charge identity.
    pub(super) fn prep_mut(&mut self, charge: (i32, Option<i64>)) -> Option<&mut DepositPreparation> {
        self.preps.get_mut(&charge)
    }
}

/// Unfit `item` from `ship` into `destination` (the station hangar):
/// bank membership and the online transition first, the loaded charge second,
/// the guarded row move last, as in a single-item unfit.
/// `online_ids` is the caller's read of `dogma::online` for this ship;
/// `loaded` is the charge type when `item`'s flag carries a positive row.
/// Returns whether `remove_member` changed a bank (the online path reports its
/// own bank change inside `set_online_core`).
pub(in crate::services::inventory) async fn unfit_slot(
    tx: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<MoveEffect>,
    ship: i64, item: &Item, destination: &Destination,
    policy: &OnlinePolicy, fences: &OnlineFences,
    charge_deposits: &mut ChargeDeposits,
    loaded: Option<(i32, Option<i64>)>,
    online_ids: &BTreeSet<i64>,
    locks: &LockedItems<'_>,
) -> Result<bool, CallError> {
    let online = online_ids.contains(&item.item_id);
    let can_online = sde.types.effects(item.type_id).iter().any(|effect| i64::from(effect.effect_id) == EFFECT_ONLINE);
    let mut bank_changed = false;
    if online && can_online {
        // Offlining the member destroys its whole bank and queues the cycle
        // stops, heat cleanup and OnWeaponBanksChanged inside the transition.
        online::set_online_core(tx, sde, policy, outbox, fences, ship, item.item_id, false).await?;
    } else {
        let master = combat::targeting_charges::master_for_member(tx, ship, item.item_id).await?;
        if !online {
            let mut modules = combat::targeting_charges::bank(tx, ship, master).await?;
            if !modules.contains(&item.item_id) { modules.push(item.item_id); }
            online::queue_cleanup(outbox, fences, ship, modules);
        }
        bank_changed = combat::banks::remove_member(tx, ship, item.item_id, master, item.item_id == master).await?;
    }
    if let Some(type_id) = loaded {
        let prep = charge_deposits.prep_mut(type_id)
            .ok_or_else(|| notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))?;
        combat::targeting_charges::unload(tx, sde, outbox, destination.item_owner, ship, item,
            destination.location, destination.flag, prep, locks).await?;
    }
    move_core(tx, sde, outbox, item, destination, None, Custody::Preserve, locks, None, None, destination.item_owner).await?;
    Ok(bank_changed)
}
