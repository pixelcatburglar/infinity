//! Startup recovery of legacy scoped roles and durable corporation kick intents.
//! Uses the canonical admission order and scheduler rows; the server wakes its runner
//! after commit and seeds runtime-governed vote actions afterwards.
use super::*;

pub async fn initialize<C: TransactionContext<()>>(db: &C, sde: &Sde, wake: impl FnOnce() + Send) -> Result<(), CallError> {
    let local = sde.corporation_roles.local;
    db.transaction(
        |tx, _: &mut ()| Box::pin(async move { infinity_storage::dao::corporations::roles::migrate_scopes(tx, local).await.map_err(db_err) }),
        |(), ()| std::future::ready(Ok(())),
    ).await?;
    db.transaction(
        |tx, _: &mut ()| Box::pin(async move {
            let rows = infinity_storage::dao::corporations::pending_kicks::all(tx).await.map_err(db_err)?;
            let corps: Vec<_> = rows.iter().map(|row| row.corporation_id).collect();
            let characters: Vec<_> = rows.iter().flat_map(|row| [row.character_id, row.issuer_id]).collect();
            if !registry::lock_admission(tx, &[], &corps, &characters).await.map_err(db_err)? {
                return Err(CallError::Internal(anyhow::anyhow!("corporation association changed during pending kick recovery")));
            }
            let now = filetime_now();
            for original in rows {
                let Some(mut row) = infinity_storage::dao::corporations::pending_kicks::get(tx, original.corporation_id, original.character_id).await.map_err(db_err)? else { continue };
                if row.requested_at != original.requested_at || row.issuer_id != original.issuer_id { continue; }
                match exit::admit(tx, || false, row.character_id, row.issuer_id, row.corporation_id, false, now).await? {
                    exit::Admission::Denied => {
                        infinity_storage::dao::corporations::pending_kicks::delete(tx, row.corporation_id, row.character_id).await.map_err(db_err)?;
                        pending_kicks::cancel(tx, &row).await.map_err(db_err)?;
                        continue;
                    }
                    exit::Admission::AwaitRoleRemoval => row.eligible_at = None,
                    exit::Admission::WaitUntil(deadline) => row.eligible_at = Some(deadline),
                    exit::Admission::Ready => row.eligible_at = Some(now),
                    exit::Admission::AwaitSafePresence => unreachable!("startup has no online pilots"),
                }
                infinity_storage::dao::corporations::pending_kicks::upsert(tx, &row).await.map_err(db_err)?;
                if row.eligible_at.is_some() { pending_kicks::schedule(tx, &row).await.map_err(db_err)?; }
                else { pending_kicks::cancel(tx, &row).await.map_err(db_err)?; }
            }
            Ok(())
        }),
        |(), ()| std::future::ready({ wake(); Ok(()) }),
    ).await?;
    Ok(())
}
