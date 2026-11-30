//! Conserve real member identities across the shared physical loss manifest.
//! The caller holds the item lock and owns the loss transaction and quantity write.
use crate::Executor;
use super::{abilities, losses, members};

/// Keep the ordinal prefix named by the manifest's frozen surviving count.
/// Ordinary stacks have no roster and stay on the ordinary inventory path.
pub async fn retain(
    ex: &(impl Executor + ?Sized), item: i64, quantity: i64, surviving: i64, at: i64,
) -> Result<(), crate::Error> {
    let Some(binding) = crate::dao::items::fighters::lock_binding(ex, item).await? else { return Ok(()) };
    let squadron = super::read(ex, item).await?.ok_or(crate::Error::StaleSnapshot("loss fighter disappeared"))?;
    let roster = members::lock_roster(ex, item, binding.roster_generation).await?;
    if quantity <= 0 || surviving < 0 || surviving > quantity || roster.len() as i64 != quantity
        || members::live_has_receipts(ex, item, binding.roster_generation).await? {
        return Err(crate::Error::StaleSnapshot("loss fighter roster changed"));
    }
    // Lock fences/resources in the same order as inventory preparation. Surviving
    // rows are never rewritten: HP, incarnation, charges and cooldowns stay exact.
    let fences = abilities::lock_fences(ex, item).await?;
    let states = abilities::member_states(ex, item, binding.roster_generation).await?;
    if states.len() != roster.len() * fences.len()
        || roster.iter().any(|member| fences.iter().any(|fence| !states.iter().any(|state|
            state.member_incarnation == member.member_incarnation && state.slot == fence.slot))) {
        return Err(crate::Error::StaleSnapshot("loss fighter resources incomplete"));
    }
    for member in roster.iter().skip(surviving as usize) {
        if losses::settle(ex, &losses::Loss { squadron_id: item, roster_generation: member.roster_generation,
            member_incarnation: member.member_incarnation, ordinal: member.ordinal, settled_at: at }).await? != 1
            || members::remove(ex, item, member.roster_generation, member.ordinal,
                member.member_incarnation, member.checkpoint_revision).await? != 1 {
            return Err(crate::Error::StaleSnapshot("loss fighter member changed"));
        }
    }
    crate::dao::items::fighters::clear_tubes(ex, &[item]).await?;
    let epoch = squadron.control_epoch.checked_add(1).ok_or(crate::Error::StaleSnapshot("loss fighter epoch exhausted"))?;
    if super::bind(ex, item, squadron.revision, None, None, epoch, "EMPTY").await?.is_none() {
        return Err(crate::Error::StaleSnapshot("loss fighter control changed"));
    }
    Ok(())
}
