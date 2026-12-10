//! Rare corporation aggression mutation and resident combat-law publication.
//! The corporation home setter shares persisted policy with public reads; the existing
//! law fence holds resident hulls until the committed schedule is installed. No expiry job.
use super::*;

pub(crate) async fn register(c: &Client, corp: i64, call: &Call<'_>) -> CallResult {
    if !call.bound { return Err(infinity_service::call::notify_error(infinity_core::messages::aggression::DIRECTOR_REQUIRED)); }
    let enabled = match call.args { [Value::Bool(value)] => *value, [Value::Int(0)] => false, [Value::Int(1)] => true,
        _ => return Err(infinity_service::call::notify_error(infinity_core::messages::aggression::DIRECTOR_REQUIRED)) };
    let me = c.session.int("charid").unwrap_or(0);
    let db = c.db.clone();
    let world = c.world.clone();
    law::owned(async move {
        let scope = crate::space::combat::law::LawScope { characters: Vec::new(), corporations: vec![corp], alliances: Vec::new(), war_owners: Vec::new() };
        let receipt = law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
        let attempt = receipt.attempt();
        let result = db.transaction(|tx, outbox: &mut Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            Box::pin(async move { infinity_social::corps::aggression::register_in(tx, outbox, me, corp, enabled, || attempt.mark_written()).await })
        }, |settings, outbox| std::future::ready(crate::db::outbox::dispatch_world(settings, outbox, &world))).await;
        match result {
            Ok(settings) => {
                receipt.rebind(&world, move |_, mut inputs| {
                    match &mut inputs.owner {
                        crate::space::combat::law::OwnerKind::Character { corporation, friendly_fire, .. }
                        | crate::space::combat::law::OwnerKind::PlayerCorporation { corporation, friendly_fire, .. } if *corporation == corp => *friendly_fire = settings,
                        _ => {}
                    }
                    inputs
                }).await;
                Ok(infinity_social::corps::aggression::wire(settings))
            }
            Err(error) => { receipt.prove(&db, &world).await; Err(error) }
        }
    }).await
}
