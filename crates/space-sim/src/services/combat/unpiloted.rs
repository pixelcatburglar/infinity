//! Transactional destruction of persistent unpiloted ships and drones.
//! Ship losses preserve the frozen physical drop and private owner report in
//! the same transaction; eligible personal items enter recovery custody.
//! Drones keep their existing loss path. Neither creates a pilot replacement
//! or player-kill reward. Live health is owned by the system actor.
use super::*;
use crate::space::combat::FirstLethalSnapshot;

pub(super) async fn destroy_in<X: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut crate::db::outbox::Outbox<X>, sde: &infinity_sde::Sde,
    system: i64, snapshot: &FirstLethalSnapshot, pending: &crate::services::ship::loss::facts::PlayerLossContext,
    loaded: &[infinity_storage::dao::items::charges::LoadedWrite],
) -> Result<bool, CallError> {
    let ship = snapshot.item_id;
    let Some(kind) = snapshot.kind else { return Ok(false) };
    let Some(items) = crate::services::ship::loss::lock_loss_items(ex, sde, ship, None, None, None, None, &[]).await? else { return Ok(false) };
    let locks = &items.locks;
    let claimed = if snapshot.is_drone {
        infinity_storage::dao::items::drones::claim_lost(ex, ship, kind, snapshot.owner_id, system).await.map_err(db_err)?
    } else {
        infinity_storage::dao::items::space_ships::claim_unpiloted(ex, ship, kind, snapshot.owner_id, system).await.map_err(db_err)?
    };
    if !claimed { return Ok(false); }
    // The victim's own loaded absolute commits before the freeze and item
    // deletes; an NPC without real modules settles an empty batch here.
    super::loaded::settle_in(ex, loaded).await?;
    let kind_source = if snapshot.is_drone { infinity_storage::dao::repairable_ship::SourceKind::Drone }
        else { infinity_storage::dao::repairable_ship::SourceKind::UnpilotedShip };
    let source = crate::services::ship::loss::facts::freeze_source(
        ex, pending, kind_source, ship, snapshot.owner_id, kind, system, snapshot.lethal_at, snapshot.position).await?;
    crate::services::clones::carrier::destroy_carried_tx(ex, outbox, sde, &items.carriers, locks,
        crate::services::clones::carrier::CarrierCloneLoss::HostLost, snapshot.lethal_at).await?;
    let character = infinity_storage::dao::corporations::registry::active_character(ex, snapshot.owner_id).await.map_err(db_err)?;
    let capture = if character {
        Some(crate::services::repairable_ship::recovery::capture_loss_in(ex, outbox, sde, locks, &source, pending.recovery_seed).await?)
    } else { None };
    if !snapshot.is_drone {
        use infinity_storage::dao::killmails::loss::{Bounty, Insurance, PhysicalLoss, Replacement, SourceBinding, SourceKind};
        let policy = pending.prepare_policy()?;
        let definitions = policy.ship_loss().ok_or_else(|| CallError::Internal(anyhow::anyhow!("invalid ship-loss policy domain")))?;
        let capsule = crate::services::ship::loss::medical::is_capsule(sde, kind);
        let retained = capture.as_ref().map_or(&[][..], |capture| capture.retained.as_slice());
        let manifest = crate::services::ship::loss::manifest::Manifest::capture(ex, sde, locks, ship, retained,
            pending.drop_seed, if capsule { 0.0 } else { definitions.drop_probability() }).await?;
        let report = manifest.report(ship);
        let kill_id = super::super::crimewatch::asset_lost_in(ex, outbox, &sde.prices, system, snapshot.owner_id,
            snapshot.loot_rights.corporation.unwrap_or(snapshot.corp_id), ship, kind, &report, &snapshot.source, snapshot.lethal_at, &snapshot.contributions).await?;
        let debris = crate::services::ship::loss::manifest::create_debris(ex, sde, ship, kind, snapshot.owner_id,
            system, snapshot.position, snapshot.lethal_at, kill_id, &snapshot.loot_rights,
            definitions.debris_lifetime_seconds()).await?;
        manifest.settle_fighters(ex, snapshot.lethal_at).await?;
        infinity_storage::dao::items::ship::delete_lost(ex, ship, &manifest.retained()).await.map_err(db_err)?;
        if let Some(debris) = debris { manifest.move_drops(ex, sde, debris.root).await?; }
        if let Some(capture) = &capture {
            crate::services::repairable_ship::recovery::finish_custody_in(ex, outbox, locks, capture).await?;
        }
        super::super::map::events::unpiloted_lost(ex, ship, system, snapshot.lethal_at).await?;
        if character {
            infinity_social::mail::delivery::deliver(ex, outbox, &infinity_social::mail::delivery::Delivery {
                sender: infinity_core::consts::NPC_CORP_INTERBUS, to_chars: vec![snapshot.owner_id],
                to_list: None, to_corp: None, title: infinity_core::messages::ship_loss::ASSET_LOSS_TITLE.into(),
                body: infinity_core::messages::ship_loss::asset_loss_body(snapshot.owner_id, ship, kill_id),
                sent: snapshot.lethal_at, recipients: Vec::new(), automated: true,
            }).await?;
        }
        let recovery = infinity_storage::dao::repairable_ship::source_proof(ex, &source).await.map_err(db_err)?;
        let physical = PhysicalLoss {
            source: SourceBinding { kind: SourceKind::UnpilotedShip, owner: snapshot.owner_id, ship_type: kind,
                system, lethal_at: snapshot.lethal_at, position: snapshot.position,
                assembly: source.shape.assembly.map(|id| id.get()), incarnation: snapshot.victim.incarnation },
            policy_namespace: policy.namespace().to_owned(), policy_version: policy.version().to_owned(),
            policy_fingerprint: *policy.fingerprint(), debris, recovery_group: recovery.group.map(|group| group.id.get()),
            replacement: Replacement::None, insurance: Insurance::Void, bounty: Bounty::NotScheduled,
        };
        if !infinity_storage::dao::killmails::loss::seal(ex, kill_id, &physical).await.map_err(db_err)? {
            return Err(CallError::Internal(anyhow::anyhow!("loss outcome seal refused")));
        }
        *infinity_core::poison::lock_or_exit(pending.expected_physical.lock()) = Some(physical);
        return Ok(true);
    }
    infinity_storage::dao::insurance::take_payout(ex, ship).await.map_err(db_err)?;
    infinity_storage::dao::items::ship::delete_lost(ex, ship, capture.as_ref().map_or(&[], |capture| capture.retained.as_slice())).await.map_err(db_err)?;
    if let Some(capture) = &capture {
        crate::services::repairable_ship::recovery::finish_custody_in(ex, outbox, locks, capture).await?;
    }
    if !snapshot.is_drone {
        super::super::map::events::unpiloted_lost(ex, ship, system, snapshot.lethal_at).await?;
    }
    Ok(true)
}

#[cfg(all(test, feature = "tests-combat"))] mod tests;
