//! Root-ordered NPC pickup claims used by an atomic inventory move batch.
//! Reuses the actor's admission, frozen slices and canonical receipt; untouched
//! loot remains transient. No transaction or second claim authority lives here.
use super::*;
use std::collections::BTreeMap;

pub(in crate::services::inventory) async fn claim(
    world: &World, identity: Identity, system: i64, sources: &[NpcLootSource], destination: i64,
) -> Result<Vec<NpcWreckGuard>, CallError> {
    let mut roots = BTreeMap::new();
    for source in sources {
        loot_take_admission(&identity, world, world.sde(), system, source).await?;
        let (_, items) = roots.entry(source.wreck.root.item_id)
            .or_insert_with(|| (source.wreck.identity.clone(), Vec::new()));
        items.push((source.item.item_id, source.item.quantity));
    }
    world.with(system, move |s| {
        let mut guards = Vec::with_capacity(roots.len());
        for (expected, mut items) in roots.into_values() {
            items.sort_unstable_by_key(|row| row.0);
            match s.claim_npc_wreck(&expected, NpcWreckAccess::Inventory(identity),
                NpcWreckOperation::TakeMany { items, character: identity.char_id, destination }) {
                NpcWreckLookup::Ready(guard) => guards.push(guard),
                NpcWreckLookup::Refused(error) => return Err(error),
                NpcWreckLookup::Busy(_) => return Err(busy()),
                _ => return Err(denied()),
            }
        }
        Ok(guards)
    }).await.ok_or_else(busy)?
}
