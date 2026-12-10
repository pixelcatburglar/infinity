//! Real QA regeneration/expiration consumers, with economic receipts left intact.
use super::*;
use infinity_core::consts::CORP_HERALDRY;
use infinity_storage::dao::daily_goals::{instances, periods, rewards};
use infinity_social::standings;
use crate::services::daily_goals::{admin::closure as operations, payments, queries, redeem};

pub(super) async fn buy(resources: &Resources, identity: &Identity, user: i64, goal: &str, at: i64) {
    use infinity_service::facts::{FactContext, FactOrigin, LoyaltyReason};
    use infinity_social::standings::LoyaltyMutation;
    let owner = identity.char_id;
    let _market = infinity_economy::market::lock().await;
    resources.db.transaction::<_, _, infinity_service::call::CallError, Outbox, _, _, _>(|tx, outbox| Box::pin(async move {
        standings::add_lp(tx, outbox, owner, CORP_HERALDRY, 7000, LoyaltyMutation { reason: LoyaltyReason::GmAdjustment, occurred_at: at, context: FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: None, station_id: None, origin: FactOrigin::Gm } }).await
    }), |(), outbox| std::future::ready(crate::db::outbox::dispatch_world((), outbox, &resources.world))).await.unwrap();
    drop(_market);
    payments::pay_for_completion(resources, identity, user, goal, at).await.unwrap();
}

pub(super) async fn exercise(resources: &Resources, identity: &Identity, user: i64, config: &DailyGoalsConfig, bounds: &periods::Bounds, claimed: &str, unclaimed: &str, paid: &str, at: i64) {
    let owner = identity.char_id;
    let db = &resources.db;
    redeem::redeem(resources, identity, user, claimed, false, at).await.unwrap();
    let claimed_receipts = rewards::list(db, owner, claimed, false).await.unwrap();
    assert!(claimed_receipts.iter().all(|r| r.claimed_at.is_some()));
    let earned = rewards::list(db, owner, unclaimed, false).await.unwrap();
    let month = instances::period(db, owner, "month", bounds.month_start).await.unwrap();
    let payment = receipts::payment(db, owner, paid).await.unwrap().unwrap();
    let balance = standings::lp_balance(db, owner, CORP_HERALDRY).await.unwrap();
    let before = instances::period(db, owner, "day", bounds.day_start).await.unwrap();
    assert!(matches!(operations::regenerate(resources, identity, user, &[21; UUID_LEN], &DailyGoalsConfig::default(), at).await, Err(Error::Forbidden)));
    assert_eq!(instances::period(db, owner, "day", bounds.day_start).await.unwrap(), before);
    let mut host = infinity_config::Config::default();
    host.game.daily_goals = config.clone();
    let login = crate::handshake::Login { user_id: user, user_name: "test".into(), role: infinity_core::consts::GM_ROLES, client_id: 1, session_id: 1, language_id: "EN".into() };
    let (_listener, _peer, mut client) = crate::services::tests::connected_client(db.clone(), resources.sde.clone(), resources.world.clone(), Arc::new(host), login).await;
    client.session.apply(vec![("charid", marshal::Value::Int(owner))]);
    db.execute("UPDATE game.accounts SET role=0 WHERE user_id=$1", &[&user]).await.unwrap();
    for line in ["/dailygoals regen".to_owned(), format!("/dailygoals expire {unclaimed}")] {
        assert!(matches!(crate::services::slash::tests::support::rpc(&mut client, &line).await, Err(infinity_service::call::CallError::User { .. })));
    }
    db.execute("UPDATE game.accounts SET role=$2 WHERE user_id=$1", &[&user, &ROLE_QA]).await.unwrap();
    assert!(receipts::audit(db, &infinity_content::uuid_text::format(&[21; UUID_LEN])).await.unwrap().is_none());
    operations::regenerate(resources, identity, user, &[22; UUID_LEN], config, at).await.unwrap();
    assert_eq!(periods::get(db, owner, "day", bounds.day_start).await.unwrap().unwrap().generation, 1);
    assert_eq!(rewards::list(db, owner, claimed, false).await.unwrap(), claimed_receipts);
    assert_eq!(rewards::list(db, owner, unclaimed, false).await.unwrap(), earned);
    assert_eq!(receipts::payment(db, owner, paid).await.unwrap(), Some(payment.clone()));
    assert_eq!(receipts::payment_count(db, owner, bounds.day_start).await.unwrap(), 1);
    assert_eq!(instances::period(db, owner, "month", bounds.month_start).await.unwrap(), month);
    let current = queries::current(resources, identity, user, at).await.unwrap();
    assert_eq!(current.len(), 13);
    for (index, goal) in current.iter().filter(|g| g.goal.category == "ordinary").take(2).enumerate() {
        progress(resources, identity, user, &[30 + index as u8; UUID_LEN], owner, &goal.goal.goal_id, u64::MAX, config, at).await.unwrap();
    }
    assert_eq!(instances::period(db, owner, "month", bounds.month_start).await.unwrap(), month);
    let bonus_earned = instances::period(db, owner, "day", bounds.day_start).await.unwrap().into_iter().filter(|g| g.category == "bonus" && g.completed_at.is_some()).count();
    assert_eq!(bonus_earned, 1, "regeneration must not mint another daily bonus");
    let mut disabled = config.clone(); disabled.enabled = false;
    assert!(matches!(operations::regenerate(resources, identity, user, &[23; UUID_LEN], &disabled, at).await, Err(Error::Unavailable)));
    operations::expire(resources, identity, user, &[24; UUID_LEN], unclaimed, &disabled, at).await.unwrap();
    assert!(instances::get(db, owner, unclaimed).await.unwrap().unwrap().voided_at.is_some());
    assert!(matches!(redeem::redeem(resources, identity, user, unclaimed, false, at).await, Err(Error::Forbidden)));
    assert!(matches!(operations::expire(resources, identity, user, &[25; UUID_LEN], paid, config, at).await, Err(Error::Forbidden)));
    operations::expire(resources, identity, user, &[26; UUID_LEN], claimed, config, at).await.unwrap();
    assert_eq!(rewards::list(db, owner, claimed, false).await.unwrap(), claimed_receipts);
    redeem::redeem(resources, identity, user, claimed, false, at).await.unwrap();
    assert_eq!(standings::lp_balance(db, owner, CORP_HERALDRY).await.unwrap(), balance);
    assert_eq!(receipts::payment(db, owner, paid).await.unwrap(), Some(payment));
    for (id, operation) in [(22, "regen"), (24, "expire"), (26, "expire")] {
        let audit = receipts::audit(db, &infinity_content::uuid_text::format(&[id; UUID_LEN])).await.unwrap().unwrap();
        assert_eq!(audit.operation, operation);
        assert_eq!((audit.actor_id, audit.subject_id), (owner, owner));
    }
}
