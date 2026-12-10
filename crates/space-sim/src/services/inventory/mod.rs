//! Inventory broker and bound inventory routing for `eve/client/script/environment/invCache.py`
//! and `invCacheContainer`. Items and custody come from `game.items` and corporate
//! records, with type and volume data from the SDE and space reachability from the
//! system actor. Crystal damage reads use dogma overrides; secure audit containers
//! share credentials, configuration and transactional logs. Item-price reads and
//! asset safety are not modelled. Stale writes and staged
//! trade items are guarded; deliveries obey corporate roles. Shared-bay movement
//! uses owner-bound permissions and retains ownership on deposit; persistent
//! debris uses the existing loot-rights and suspect-flag rules. POS tower
//! control is not implemented. Ordinary NPC wreck roots and their untaken loot
//! live only in the owning system actor: reads and
//! in-place mutations never reach `game.items` or the economy lock, only the
//! taken slice is staged inside the existing movement transaction, and
//! persistent deposits into transient roots are refused. Bound saved-fit apply
//! and strip on an own assembled ship in the station hangar reuse the same
//! movement, charge, bank and fitting rules inside one transaction. Station
//! multi-fitting shares those cores; structures and in-space refits are unsupported.
//! Add/MultiAdd into eligible holds of an own active ship honor its actor-owned
//! automatic compression preference inside the existing item transaction.

use crate::client::Client;
use infinity_core::consts::FLAG_HIDDEN_MODIFIERS;
use infinity_service::call::{Call, CallResult};

pub(super) mod gm;
pub(crate) mod expert_systems;
pub(crate) mod holds;
pub(crate) mod deployable_access;
pub(crate) mod hold_storage;
pub(crate) mod movement;
pub(crate) mod destination;
pub(crate) mod reachability;
pub(in crate::services) mod bay_access;
pub(crate) mod access;
pub(crate) mod notifications;
pub(in crate::services) mod lifecycle;
pub(in crate::services) mod debris;
pub(crate) mod persistent_debris;
pub(crate) mod fuel;
pub(crate) mod stacks;
pub(crate) mod labels;
pub(crate) mod trashing;
pub(crate) mod secure;
pub(crate) mod audit;
mod inv_broker;
mod reads;
mod crystals;
pub(in crate::services) mod npc_loot;
pub(in crate::services) mod site_containers;
mod plex;
#[cfg(not(test))]
mod inv_inventory;
#[cfg(test)]
pub(in crate::services) mod inv_inventory;
pub(in crate::services) mod fitting;
pub(in crate::services) mod project_deliveries;
/// const.containerHangar: "my hangar in the current station".
pub(in crate::services) const CONTAINER_HANGAR: i64 = 10004;
/// inventorycommon.const.containerCorpMarket: corporation station deliveries.
const CONTAINER_CORP_MARKET: i64 = 10012;
/// Internal bound-object name for a single inventory.
pub const INVENTORY: &str = "invInventory";


/// `inventorycommon/const.py` `flagHiddenModifers` (original spelling): the
/// internal tactical-mode flag; such items move only with their whole hull and
/// are never a selected move or destruction root.
pub(crate) fn is_internal_modifier_flag(flag: i32) -> bool {
    flag == FLAG_HIDDEN_MODIFIERS
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        INVENTORY => Some(inv_inventory::inventory(c, call).await),
        "invbroker" => inv_broker::broker(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-inventory"))] mod tests;
