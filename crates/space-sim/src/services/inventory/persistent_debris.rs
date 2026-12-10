//! Durable expiry for ordinary player-loss wrecks and salvage containers.
//! The scheduler carries the original absolute deadline; the item closure and
//! lifecycle row are checked under the existing economy and condition gates.
//! Legacy debris without this lifecycle is owned by its original producer.

use std::{future::Future, pin::Pin, sync::Arc};
use serde::Deserialize;
use crate::{db::{outbox::{dispatch_world, Outbox}, Db}, space::World}; use infinity_storage::jobs::Job; use infinity_service::call::{db_err, CallError};
use infinity_core::time::filetime_now;

pub(crate) const KIND: &str = "inventory.persistent_debris.expiry";

#[derive(Clone, Copy, Deserialize)]
struct Payload { root: i64, deadline: i64 }

pub(crate) fn job_id(root: i64) -> String { format!("{KIND}:{root}") }

pub(crate) fn job(root: i64, deadline: i64) -> Job {
    Job { id: job_id(root), kind: KIND.into(), due_at: deadline,
        payload: serde_json::json!({"root": root, "deadline": deadline}).to_string() }
}

pub(crate) fn handle(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&job.payload)?;
        if payload.root <= 0 || job.kind != KIND || job.id != job_id(payload.root) { return Ok(()); }
        let _market = infinity_economy::market::lock().await;
        let Some(root) = infinity_storage::dao::items::loot_rights::root(&db, payload.root).await? else { return Ok(()) };
        let system = root.location_id;
        let _gate = if world.with(system, |_| ()).await.is_some() {
            Some(world.lock_condition_snapshot(system).await?)
        } else { None };
        let sde = world.sde().clone();
        let removed = db.transaction(
            |tx, outbox: &mut Outbox| {
                let sde = sde.clone();
                Box::pin(async move {
                    let Some(items) = crate::services::ship::loss::lock_loss_items(tx, &sde, payload.root, None, None, None, None, &[]).await? else { return Ok(false) };
                    let Some(meta) = infinity_storage::dao::items::persistent_debris::get_for_update(tx, payload.root).await.map_err(db_err)? else { return Ok(false) };
                    if meta.expires_at != payload.deadline || filetime_now() < meta.expires_at { return Ok(false); }
                    if !items.locks.row(payload.root).is_some_and(|row| row.location_id == system) { return Ok(false); }
                    crate::services::clones::carrier::destroy_carried_tx(tx, outbox, &sde, &items.carriers,
                        &items.locks, crate::services::clones::carrier::CarrierCloneLoss::HostLost, meta.expires_at).await?;
                    infinity_storage::dao::items::ship::delete_lost(tx, payload.root, &[]).await.map_err(db_err)?;
                    Ok(true)
                })
            },
            |removed, outbox| {
                let world = &world;
                async move { dispatch_world(removed, outbox, world) }
            },
        ).await.map_err(|error: CallError| anyhow::anyhow!("debris expiry failed: {error:?}"))?;
        if removed { world.remove_ball(system, payload.root).await; }
        Ok(())
    })
}

/// Real source identity, shared by structure loss and authorized stock theft.
pub(crate) struct DropSource {pub item:i64,pub corporation:i64,pub system:i64,pub type_id:i32}
/// Persist a pickup root and its expiry in the source asset transaction.
pub(crate) async fn create_drop(ex:&(impl infinity_storage::Executor+?Sized),sde:&infinity_sde::Sde,source:DropSource,position:[f64;3],now:i64,amounts:&[(i64,i64)],wreck:bool,killmail:Option<i64>)->Result<i64,CallError> {
    let rights=infinity_storage::dao::items::loot_rights::LootRights{owner:source.corporation,corporation:Some(source.corporation),fleet:None,abandoned:!wreck};
    create_owned_drop(ex,sde,source,position,now,amounts,wreck,killmail,rights,None).await
}
/// Personal asset loss uses the same durable debris mechanism, with the actual
/// character as owner and its corporation only as a loot-rights affiliation.
pub(crate) async fn create_personal_drop(ex:&(impl infinity_storage::Executor+?Sized),sde:&infinity_sde::Sde,source:DropSource,owner:i64,position:[f64;3],now:i64,amounts:&[(i64,i64)],killmail:i64,wreck_type:i32)->Result<i64,CallError> {
    let rights=infinity_storage::dao::items::loot_rights::LootRights{owner,corporation:Some(source.corporation),fleet:None,abandoned:false};
    create_owned_drop(ex,sde,source,position,now,amounts,true,Some(killmail),rights,Some(wreck_type)).await
}
async fn create_owned_drop(ex:&(impl infinity_storage::Executor+?Sized),sde:&infinity_sde::Sde,source:DropSource,position:[f64;3],now:i64,amounts:&[(i64,i64)],wreck:bool,killmail:Option<i64>,rights:infinity_storage::dao::items::loot_rights::LootRights,wreck_type:Option<i32>)->Result<i64,CallError> {
    use infinity_storage::dao::items::{creation,transfers,loot_rights,persistent_debris::{self,DebrisMeta,DebrisKind}};
    let refused=||infinity_service::call::notify_error(infinity_core::messages::INSUFFICIENT_ROLE_FOR_OPERATION);
    let pin=crate::lua::content_policy("ship_loss")?;
    let lifetime=pin.ship_loss().ok_or_else(refused)?.debris_lifetime_seconds();
    let type_id=if let Some(type_id)=wreck_type {type_id} else if wreck {
        let ty=sde.types.get(source.type_id).ok_or_else(refused)?;
        sde.wrecks.get(source.type_id,ty.group_id.ok_or_else(refused)?,ty.race_id.unwrap_or(0)).ok_or_else(refused)?
    }else{infinity_core::consts::TYPE_CARGO_CONTAINER};
    let root=creation::positioned(ex,type_id,rights.owner,source.system,position).await.map_err(db_err)?;
    loot_rights::insert(ex,root,&rights).await.map_err(db_err)?;
    for &(type_id,quantity) in amounts {if quantity>0 {transfers::insert(ex,i32::try_from(type_id).map_err(db_err)?,rights.owner,root,0,quantity).await.map_err(db_err)?;}}
    let deadline=now+lifetime*infinity_core::consts::FILETIME_SECOND;
    persistent_debris::insert(ex,&DebrisMeta{root,source_ship_id:if wreck{source.item}else{root},killmail_id:killmail,kind:if wreck{DebrisKind::Wreck}else{DebrisKind::ResidualCan},created_at:now,expires_at:deadline}).await.map_err(db_err)?;
    crate::scheduler::schedule(ex,&job(root,deadline)).await.map_err(db_err)?;
    Ok(root)
}

#[cfg(all(test, feature = "tests-inventory"))]
mod tests;
