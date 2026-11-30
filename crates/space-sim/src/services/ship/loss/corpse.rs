//! A real piloted capsule's physical remains, created in its loss transaction.
//! The client Corpse object resolves its victim label through evelocations;
//! gender and name come from game.characters, and the named game.items root
//! shares game.persistent_debris and its absolute expiry job. No implants or
//! child inventory are placed inside the corpse.
use infinity_core::consts::{FILETIME_SECOND, GROUP_BIOMASS, TYPE_CORPSE, TYPE_CORPSE_FEMALE};
use {infinity_storage::{dao::items::{creation, inventory, persistent_debris::{self, DebrisKind, DebrisMeta}}, Executor}}; use infinity_service::call::{db_err, CallError};
use infinity_sde::Sde;

pub(super) async fn create(
    ex: &(impl Executor + ?Sized), sde: &Sde, source: i64, owner: i64,
    system: i64, position: [f64; 3], lethal_at: i64, killmail: i64, lifetime_seconds: i64,
) -> Result<Option<infinity_storage::dao::killmails::loss::DebrisOutcome>, CallError> {
    let victim = infinity_storage::dao::characters::social::public_info(ex, owner, FILETIME_SECOND,
        infinity_core::consts::FILETIME_UNIX_EPOCH).await.map_err(db_err)?
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("corpse victim missing")))?;
    // carbon/common/lib/const.py: genderFemale = 0, genderMale = 1.
    let kind = if victim.gender_id == 0 { TYPE_CORPSE_FEMALE } else { TYPE_CORPSE };
    if sde.types.get(kind).and_then(|ty| ty.group_id) != Some(GROUP_BIOMASS) {
        return Err(CallError::Internal(anyhow::anyhow!("corpse SDE type missing")));
    }
    let duration = lifetime_seconds.checked_mul(FILETIME_SECOND)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("corpse duration overflow")))?;
    let deadline = lethal_at.checked_add(duration)
        .ok_or_else(|| CallError::Internal(anyhow::anyhow!("corpse deadline overflow")))?;
    let root = creation::positioned(ex, kind, owner, system, position).await.map_err(db_err)?;
    if !inventory::rename(ex, root, &victim.name, owner, kind, system, 0, i32::MAX).await.map_err(db_err)? {
        return Err(CallError::Internal(anyhow::anyhow!("corpse name refused")));
    }
    persistent_debris::insert(ex, &DebrisMeta { root, source_ship_id: source,
        killmail_id: Some(killmail), kind: DebrisKind::Corpse, created_at: lethal_at, expires_at: deadline }).await.map_err(db_err)?;
    crate::scheduler::schedule(ex, &crate::services::inventory::persistent_debris::job(root, deadline)).await.map_err(db_err)?;
    Ok(Some(infinity_storage::dao::killmails::loss::DebrisOutcome { root, expires_at: deadline }))
}
