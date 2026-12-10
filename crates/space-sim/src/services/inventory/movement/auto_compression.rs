//! Automatic compression during bound inventory deposits from invCache.py.
//! Actor facts are sampled once before the existing move transaction. The normal
//! move admission, loaded-hold settlement and locked destination remain authoritative;
//! conversion uses the shared compression rule and preserves item binding identity.
//! No background work or additional transaction is introduced.
use super::*;
use std::collections::BTreeSet;
use crate::services::mining::in_space_compression_mgr as compression;

#[derive(Clone, Default)]
pub(in crate::services::inventory) struct AutoCompression(BTreeSet<i32>);

impl AutoCompression {
    pub(in crate::services::inventory) async fn capture(
        identity: &Identity, world: &World, sde: &Arc<Sde>, system: Option<i64>,
        location: i64, flag: i32, types: impl Iterator<Item = i32>,
    ) -> Self {
        if identity.station_id.is_some() || identity.ship_id != Some(location)
            || !compression::eligible_hold(flag) { return Self::default(); }
        let Some(system) = system else { return Self::default() };
        let character = identity.char_id;
        let types: BTreeSet<_> = types.filter(|&ty| sde.compression.get(ty).is_some()).collect();
        if types.is_empty() { return Self::default(); }
        let sde = sde.clone();
        world.with(system, move |actor| {
            if !actor.pilot_ball(character).is_some_and(|ship| ship.id == location) { return Self::default(); }
            Self(types.into_iter().filter(|&ty| actor.auto_compresses(location, ty, &sde)).collect())
        }).await.unwrap_or_default()
    }

    pub(in crate::services::inventory) fn applies(&self, item: &Item) -> bool {
        !item.singleton && item.quantity > 0 && self.0.contains(&item.type_id)
    }
}

pub(in crate::services::inventory) async fn move_compressed<X: Send>(
    tx: &(impl Executor + ?Sized), sde: &Arc<Sde>, outbox: &mut Outbox<X>,
    item: &Item, destination: &Destination, take: Option<i64>, custody: Custody,
    locks: &infinity_storage::dao::items::parent_locks::LockedItems<'_>,
    audience: Option<&super::super::notifications::ResolvedAudience>, actor: i64,
) -> Result<i64, CallError> {
    let binding = validation::validate(tx, sde, item, destination, take, custody, locks).await?;
    let output = compression::output_type(sde, item.type_id)?;
    let quantity = take.unwrap_or(item.quantity);
    let same = item.location_id == destination.location && item.flag_id == destination.flag;
    let additions = [
        super::super::hold_storage::Addition { type_id: output, singleton: false, quantity },
        super::super::hold_storage::Addition { type_id: item.type_id, singleton: false, quantity: item.quantity - quantity },
    ];
    let count = if same && quantity < item.quantity { 2 } else { 1 };
    let excluded = if same { std::slice::from_ref(&item.item_id) } else { &[] };
    super::super::hold_storage::check_destination(tx, sde, destination.capacity_owner, destination.location, destination.flag,
        &additions[..count], super::super::hold_storage::Replaced { items: excluded, reloads: &[] },
        super::super::hold_storage::CapacitySource::Current).await?;
    let corporate = corporate_custody(tx, Some(sde), item.item_id).await?.is_some();
    let receipt = compression::convert_stack_in(tx, sde, outbox, item, destination, quantity, binding, locks).await?;
    if corporate {
        let remaining = item.quantity - quantity;
        let after = if remaining > 0 { Item { quantity: remaining, ..item.clone() } }
            else { Item { location_id: LOCATION_JUNKYARD, ..item.clone() } };
        let change = if remaining > 0 { (IX_STACK_SIZE, Value::Int(item.quantity)) }
            else { (IX_LOCATION_ID, Value::Int(item.location_id)) };
        notify_corp_item_change(tx, outbox, &after, vec![change]).await?;
    }
    if let Some(audience) = audience {
        let remaining = item.quantity - quantity;
        let after = if remaining > 0 { Item { quantity: remaining, ..item.clone() } }
            else { Item { location_id: LOCATION_JUNKYARD, ..item.clone() } };
        let change = if remaining > 0 { (IX_STACK_SIZE, Value::Int(item.quantity)) }
            else { (IX_LOCATION_ID, Value::Int(item.location_id)) };
        audience.item_change(outbox, item, &after, vec![change], actor);
        for row in receipt.rows() {
            let (old, change) = match row.old_quantity {
                Some(quantity) => (Item { quantity, ..row.item.clone() }, (IX_STACK_SIZE, Value::Int(quantity))),
                None => (Item { location_id: LOCATION_JUNKYARD, ..row.item.clone() }, (IX_LOCATION_ID, Value::Int(LOCATION_JUNKYARD))),
            };
            audience.item_change(outbox, &old, &row.item, vec![change], actor);
        }
    }
    super::super::audit::movement(tx, sde, item, destination.location, actor, quantity).await?;
    Ok(receipt.last().item_id)
}
