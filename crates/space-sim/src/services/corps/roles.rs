//! CEO resignation law acknowledgement and publication adapter.
//! Closed authority, succession and dissolution rules live in infinity-social. The server
//! retains owned law execution and World proof after the real transaction commits.
use super::*;
/// `ResignFromCEO(newCeoID=None)`. Without a successor it returns the members who could be
/// one for the CEO to pick from; a CEO alone closes the corporation, and a CEO without
/// eligible successors closes it and sends everyone back to their school corporations.
pub(super) async fn resign_ceo(db: &Db, sde: &Arc<infinity_sde::Sde>, world: &World, me: i64, bound: i64, successor: Option<i64>) -> CallResult {
    match infinity_social::corps::leadership::prepare(db, sde, me, bound, successor).await? {
        infinity_social::corps::leadership::Resignation::Choices(candidates) => Ok(Value::list(candidates.into_iter().map(Value::Int))),
        infinity_social::corps::leadership::Resignation::Handover { corporation: corp, next } => {
            let now = filetime_now();
            db.transaction(
                |tx, outbox: &mut Outbox| {
                    let sde = sde.clone();
                    Box::pin(async move {
                    infinity_social::corps::leadership::handover_in(tx, &sde, outbox, corp, me, next, now).await
                    })
                },
                |value, outbox| std::future::ready({ crate::scheduler::wake(); dispatch_world(value, outbox, world) }),
            ).await?;
            info!(target: "infinity_server::services::corps::roles", "corporations: {me} handed {corp} to {next}");
            Ok(Value::None)
        }
        infinity_social::corps::leadership::Resignation::Dissolve { corporation: corp, others } => {
            let mut cohort = others.clone();
            cohort.push(me);
            let scope = crate::space::combat::law::LawScope {
                characters: cohort, corporations: vec![corp], alliances: Vec::new(), war_owners: Vec::new(),
            };
            let db = db.clone();
            let world = world.shared().ok_or_else(|| infinity_service::call::CallError::Internal(anyhow::anyhow!("world unavailable during corporation dissolution")))?;
            let now = filetime_now();
            let sde = sde.clone();
            // The dissolution, its market guard and its law publication are
            // owned here; a dropped caller cannot leave members half-moved.
            super::super::crimewatch::law::owned(async move {
            let resources = crate::services::projects::Resources::from_world(&world).map_err(CallError::from)?;
            loop {
            let prepared = match crate::services::projects::departure::Prepared::prepare(&resources, corp, &scope.characters).await {
                Ok(prepared) => Arc::new(prepared),
                Err(crate::services::projects::Error::Conflict) => continue,
                Err(error) => return Err(CallError::from(error)),
            };
            let _market = infinity_economy::market::lock().await;
            let receipt = super::super::crimewatch::law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
            let attempt = receipt.attempt();
            let post = world.clone();
            let result = db.transaction::<_, _, crate::services::projects::Error, crate::db::outbox::Outbox, _, _, _>(
                |tx, outbox| {
                    outbox.law_attempt(attempt.clone());
                    let attempt = attempt.clone();
                    let others = others.clone();
                    let sde = sde.clone();
                    let prepared = Arc::clone(&prepared);
                    let resources = resources.clone();
                    let cohort = scope.characters.clone();
                    Box::pin(async move {
                        prepared.prelock(tx, &cohort).await?;
                        infinity_social::corps::leadership::dissolve_in(tx, &sde, outbox, corp, me, others, now, || attempt.mark_written(),
                            move |tx, outbox| Box::pin(async move { prepared.settle(tx, outbox, &resources, Some((me, now))).await })).await
                    })
                },
                |value, outbox| std::future::ready({
                    crate::scheduler::wake();
                    if let Err(error) = dispatch_world((), outbox, &post) { tracing::warn!(?error, "committed corporation dissolution publication failed"); }
                    Ok(value)
                }),
            ).await;
            match result {
                Err(crate::services::projects::Error::Conflict) => {
                    receipt.restore(&world).await;
                    drop(_market);
                    continue;
                }
                Ok(_moved) => { drop(_market); receipt.prove(&db, &world).await; return Ok(Value::None); }
                Err(error) => { drop(_market); receipt.prove(&db, &world).await; return Err(error.into()); }
            }
            }
            }).await
        }
    }
}
