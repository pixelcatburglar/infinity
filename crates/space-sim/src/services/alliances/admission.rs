//! Atomic alliance application decisions and corporation admission.
//! The alliance and corporation registry clients use game alliance applications,
//! corporation membership and history through the DAOs. Governance is separate.
use infinity_core::time::{filetime_now};
use super::*;
use infinity_service::identity::Identity;

use infinity_social::alliances::admission::{Decision, actor_corp};
/// Read private applications under the same authority locks as mutation.
pub(crate) async fn applications(db: &Db, identity: &Identity, alliance: i64) -> CallResult {
    let corp = actor_corp(db, identity).await?;
    let identity = *identity;
    db.transaction(|tx, _: &mut ()| {
        let identity = identity;
        Box::pin(async move {
            infinity_social::alliances::admission::applications(tx, &identity, alliance, corp).await
        })
    }, |value, ()| std::future::ready(Ok(value))).await
}

/// All entry points share the same ordered locks, guarded transition and membership effects.
pub(crate) async fn decide(db: &Db, world: &World, identity: &Identity, alliance: i64, corp: i64, decision: Decision) -> Result<(), CallError> {
    use crate::services::sovereignty::governance::{self, PreparedAllianceChange};
    loop {
        let now = filetime_now();
        let prepared = if matches!(&decision, Decision::Manager { state, .. } if *state == APP_REJECTED) {
            PreparedAllianceChange::NoOwnershipChange
        } else {
            match governance::prepare(db, corp, now).await {
                Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
                result => result?,
            }
        };
        if matches!(prepared, PreparedAllianceChange::NoOwnershipChange) {
            let admitted = governance::admit(world, prepared, Some(identity.char_id))?;
            match decide_inner(db, world, identity, alliance, corp, decision.clone(), now, admitted).await {
                Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
                result => return result,
            }
        }
        let db = db.clone();
        let world = world.shared().ok_or_else(|| notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))?;
        let identity = *identity;
        return tokio::spawn(async move {
            let mut prepared = prepared;
            let mut now = now;
            loop {
                let result = if matches!(prepared, PreparedAllianceChange::NoOwnershipChange) {
                    let admitted = governance::admit(&world, prepared, Some(identity.char_id))?;
                    decide_inner(&db, &world, &identity, alliance, corp, decision.clone(), now, admitted).await
                } else {
                    let _market = infinity_economy::market::lock().await;
                    let admitted = governance::admit(&world, prepared, Some(identity.char_id))?;
                    decide_inner(&db, &world, &identity, alliance, corp, decision.clone(), now, admitted).await
                };
                match result {
                    Err(error) if crate::services::sovereignty::is_stale(&error) => {
                        now = filetime_now();
                        prepared = loop {
                            match governance::prepare(&db, corp, now).await {
                                Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
                                result => break result?,
                            }
                        };
                    }
                    result => return result,
                }
            }
        }).await.map_err(db_err)?;
    }
}

async fn decide_inner(db: &Db, world: &World, identity: &Identity, alliance: i64, corp: i64, decision: Decision, now: i64, admitted: crate::services::sovereignty::governance::AdmittedAllianceChange) -> Result<(), CallError> {
    let actor = actor_corp(db, identity).await?;
    let mut alliances: Vec<i64> = dao::applications(db, dao::ApplicationFilter::Corporation(corp)).await.map_err(db_err)?.into_iter().map(|a| a.alliance).collect();
    alliances.push(alliance);
    alliances.sort_unstable(); alliances.dedup();
    
    let identity = *identity;
    let admitted = std::sync::Arc::new(admitted);
    let rejecting = matches!(&decision, Decision::Manager { state, .. } if *state == APP_REJECTED);
    let scope = crate::space::combat::law::LawScope {
        characters: Vec::new(), corporations: vec![corp], alliances: vec![alliance], war_owners: vec![corp, alliance],
    };
    let db = db.clone();
    let world = world.shared().ok_or_else(|| infinity_service::call::CallError::Internal(anyhow::anyhow!("world unavailable during alliance decision")))?;
    // The decision, its publication and any proof are owned here.
    crate::services::crimewatch::law::owned(async move {
    let receipt = crate::services::crimewatch::law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
    let attempt = receipt.attempt();
    let post = world.clone();
    let written = db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
        outbox.law_attempt(attempt.clone());
        let attempt = attempt.clone();
        let alliances = alliances.clone();
        let decision = decision.clone();
        let identity = identity;
        let admitted = std::sync::Arc::clone(&admitted);
        Box::pin(async move {
            infinity_social::alliances::admission::decide(tx, outbox, &identity, actor, alliance, corp, &alliances, &decision, now, &admitted, || attempt.mark_written()).await
        })
    }, |value, outbox| std::future::ready(dispatch_world(value, outbox, &post))).await;
    match written {
        Ok(()) if rejecting => { receipt.restore(&world).await; Ok(()) }
        Ok(()) => {
            let wars = infinity_storage::dao::wars::by_owners(&db, &[corp, alliance]).await.map_err(db_err)?;
            let intervals: Vec<_> = wars.into_iter().filter(|war| !matches!(war.state, infinity_storage::dao::wars::State::Ended)).map(|war| {
                crate::space::combat::law::WarInterval {
                    war_id: war.war_id, declared_by: war.declared_by, against: war.against,
                    starts_at: war.starts_at, finishes_at: war.finishes_at,
                }
            }).collect();
            let joined = alliance;
            receipt.rebind(&world, move |_claim, mut inputs| {
                match &inputs.owner {
                    crate::space::combat::law::OwnerKind::PlayerCorporation { corporation, friendly_fire, .. } if *corporation == corp => {
                        inputs.owner = crate::space::combat::law::OwnerKind::PlayerCorporation { corporation: corp, alliance: Some(joined), friendly_fire: *friendly_fire };
                        inputs.wars = intervals.clone();
                    }
                    crate::space::combat::law::OwnerKind::Character { character, corporation, friendly_fire, security, .. } if *corporation == corp => {
                        inputs.owner = crate::space::combat::law::OwnerKind::Character { character: *character, corporation: corp, alliance: Some(joined), friendly_fire: *friendly_fire, security: security.clone() };
                        inputs.wars = intervals.clone();
                    }
                    _ => {}
                }
                inputs
            }).await;
            Ok(())
        }
        Err(error) => { receipt.prove(&db, &world).await; Err(error) }
    }
    }).await
}
