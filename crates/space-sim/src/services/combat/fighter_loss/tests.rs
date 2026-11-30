//! One real-DAO matrix for a squadron member loss. No ship, wreck, or bounty branch.
use super::*;
use infinity_storage::dao::fighters::members::Member;
use infinity_storage::dao::items::fighters::{Binding, LockedItem};
use crate::db::outbox::Outbox;
use crate::space::combat::squadron::{LossMember, LossPreimage, LossProof, MemberLossBatch};

fn binding(roster: i64) -> Binding {
    Binding { roster_generation: roster, controller_ship_id: None, controller_character_id: None, tube_flag: None }
}

/// The durable preimage the transaction locks before it writes: the item row,
/// the squadron/tube binding and one member row per captured casualty.
fn preimage(quantity: i64, members: Vec<Member>) -> LossPreimage {
    LossPreimage {
        binding: binding(1),
        item: LockedItem { quantity, owner_id: 4, type_id: 7, location_id: 1, flag_id: 0, singleton: true },
        members,
    }
}

/// The committed damage identities for one squadron, read back exactly as the
/// production encoder journaled them. No key text is rebuilt here.
async fn journals(db: &crate::db::Db, item: i64) -> Vec<(String, i64, String)> {
    db.query("SELECT source_key, ordinal, payload::text AS payload FROM game.progress_events WHERE kind='DamageApplied' AND (payload->'DamageApplied'->'target'->>'item_id')::bigint=$1 ORDER BY source_key, ordinal", &[&item]).await.unwrap()
        .iter().map(|row| (row.get::<_, String>("source_key"), row.get::<_, i64>("ordinal"), row.get::<_, String>("payload"))).collect()
}

fn batch(item: i64, owner: i64, type_id: i32, incarnation: i64, ordinal: u8, quantity: i64) -> MemberLossBatch {
    MemberLossBatch {
        token: 1, squadron_id: item, generation: 1, settled_at: 10, terminal: false, in_flight: false, preimage: None, pending_damage: None, completion: None,
        members: vec![LossMember {
            roster_generation: 1, ordinal, incarnation, checkpoint_revision: 0, shield: 0.0, quantity,
            owner_id: owner, location_id: 1, type_id, singleton: true,
        }],
    }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn member_loss_commits_once_and_the_receipt_outlives_the_item() {
    let cfg = crate::tests::database::test_database();
    let (mut client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move { connection.await.unwrap(); });
    let mut tx = client.transaction().await.unwrap();
    let mut outbox = Outbox::<()>::default();
    tx.execute("INSERT INTO game.lua_content_versions (namespace, version, schema_version, compiler_identity, fingerprint) VALUES ('fighters','1/digest',1,'fighters-policy-v1',decode(repeat('00',32),'hex')) ON CONFLICT DO NOTHING", &[]).await.unwrap();
    let item = infinity_storage::dao::items::creation::positioned(&tx, 7, 4, 1, [0.0; 3]).await.unwrap();
    let last = infinity_storage::dao::items::creation::positioned(&tx, 7, 4, 1, [0.0; 3]).await.unwrap();
    for id in [item, last] {
        infinity_storage::dao::fighters::insert(&tx, &infinity_storage::dao::fighters::Squadron {
            item_id: id, content_namespace: "fighters".into(), content_version: "1/digest".into(), roster_generation: 1,
            controller_ship_id: None, controller_character_id: None, control_epoch: 0, state: "READY".into(), revision: 0,
        }).await.unwrap();
    }
    let member = infinity_storage::dao::fighters::members::Member { squadron_id: item, roster_generation: 1, ordinal: 0, member_incarnation: 11, shield: 0.5, checkpoint_revision: 0 };
    let survivor = infinity_storage::dao::fighters::members::Member { squadron_id: item, roster_generation: 1, ordinal: 1, member_incarnation: 12, shield: 1.0, checkpoint_revision: 0 };
    infinity_storage::dao::fighters::members::insert(&tx, &member).await.unwrap();
    infinity_storage::dao::fighters::members::insert(&tx, &survivor).await.unwrap();
    infinity_storage::dao::fighters::members::insert(&tx, &infinity_storage::dao::fighters::members::Member { squadron_id: last, roster_generation: 1, ordinal: 1, member_incarnation: 21, shield: 1.0, checkpoint_revision: 0 }).await.unwrap();
    tx.execute("UPDATE game.items SET quantity=2 WHERE item_id=$1", &[&item]).await.unwrap();
    let mut loss = batch(item, 4, 7, 11, 0, 2);
    loss.preimage = Some(preimage(2, vec![member.clone()]));
    let last_member = infinity_storage::dao::fighters::members::Member { squadron_id: last, roster_generation: 1, ordinal: 1, member_incarnation: 21, shield: 1.0, checkpoint_revision: 0 };
    let last_preimage = preimage(1, vec![last_member.clone()]);
    // This NPC source has no pilot/controller incarnation or controller assembly.
    let source = crate::space::combat_facts::CombatSource { actual_actor_character: None, entity: crate::lua::events::combat::CombatEntity { item_id: 5, type_id: 10, incarnation: [5; 16], character_id: None, corporation_id: None, alliance_id: None, faction_id: None }, context: infinity_service::facts::FactContext { corporation_id: None, alliance_id: None, faction_id: None, ship_id: None, ship_type_id: None, system_id: Some(1), station_id: None, origin: infinity_service::facts::FactOrigin::Natural }, source_is_npc: true, npc_security_multiplier: None, controller_incarnation: None, controller_assembly_id: None, module_id: None, effect_id: None, weapon_type_id: None, activation: [5; 16], sequence: 7 };
    let mut amount = infinity_core::binary_amount::ExactBinarySum::default();
    assert!(amount.try_add(0.5));
    loss.pending_damage = Some(crate::space::combat_facts::PendingDamage { settlement: crate::lua::events::combat::SettlementId { source_instance: source.activation, generation: 3, sequence: 7, target_id: item, target_incarnation: [item as u8; 16] }, source, target: crate::lua::events::combat::CombatEntity { item_id: item, type_id: 7, incarnation: [item as u8; 16], character_id: None, corporation_id: None, alliance_id: None, faction_id: None }, occurred_at: 10, amounts: [amount.clone(), infinity_core::binary_amount::ExactBinarySum::default(), amount], slice: 4, qualification_epoch: 5, boundary_at: 6 });
    assert_eq!(commit(&tx, &mut outbox, &loss).await.unwrap(), LossProof::Committed { preimage: Some(loss.preimage.clone().unwrap()) });
    assert_eq!(crate::db::outbox::tests::split(std::mem::replace(&mut outbox, Outbox::<()>::default())).1.len(), 2);
    assert_eq!(tx.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("quantity"), 1);
    assert!(tx.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().is_some());
    assert!(infinity_storage::dao::fighters::members::lock(&tx, item, 1, 0).await.unwrap().is_none());
    assert!(infinity_storage::dao::fighters::members::lock(&tx, item, 1, 1).await.unwrap().is_some());
    assert!(infinity_storage::dao::fighters::members::checkpoint(&tx, &member).await.unwrap().is_none());
    let save = tx.savepoint("known_rollback").await.unwrap();
    let mut rolled_box = Outbox::<()>::default();
    let mut rolled = batch(last, 4, 7, 21, 1, 1);
    rolled.preimage = Some(last_preimage.clone());
    assert_eq!(commit(&save, &mut rolled_box, &rolled).await.unwrap(), LossProof::Committed { preimage: Some(last_preimage.clone()) });
    save.rollback().await.unwrap();
    assert_eq!(prove(&tx, &rolled).await.unwrap(), LossProof::RolledBack);
    assert_eq!(commit(&tx, &mut outbox, &batch(last, 99, 7, 21, 1, 1)).await.unwrap(), LossProof::Unknown);
    assert_eq!(commit(&tx, &mut outbox, &batch(last, 4, 7, 99, 1, 1)).await.unwrap(), LossProof::Unknown);
    assert_eq!(tx.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&last]).await.unwrap().get::<_, i64>("quantity"), 1);
    let mut survivor_loss = batch(last, 4, 7, 21, 1, 1);
    survivor_loss.preimage = Some(last_preimage.clone());
    assert_eq!(commit(&tx, &mut outbox, &survivor_loss).await.unwrap(), LossProof::Committed { preimage: Some(last_preimage.clone()) });
    assert!(tx.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&last]).await.unwrap().is_none());
    assert!(infinity_storage::dao::fighters::members::lock(&tx, last, 1, 1).await.unwrap().is_none());
    assert!(infinity_storage::dao::fighters::losses::settled(&tx, last, 1, 21).await.unwrap());
    // A later claim of an already committed batch keeps the preimage it captured before the item went.
    assert_eq!(commit(&tx, &mut outbox, &survivor_loss).await.unwrap(), LossProof::Committed { preimage: Some(last_preimage.clone()) });
    assert_eq!(prove(&tx, &survivor_loss).await.unwrap(), LossProof::Committed { preimage: Some(last_preimage.clone()) });
    let partial = tx.savepoint("partial_receipt").await.unwrap();
    let mut both = batch(item, 4, 7, 11, 0, 1);
    both.members.push(batch(item, 4, 7, 12, 1, 1).members[0]);
    both.preimage = Some(preimage(1, vec![member.clone(), survivor.clone()]));
    assert_eq!(prove(&partial, &both).await.unwrap(), LossProof::Unknown);
    assert_eq!(commit(&partial, &mut outbox, &both).await.unwrap(), LossProof::Unknown);
    assert_eq!(partial.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("quantity"), 1);
    partial.rollback().await.unwrap();
    let mut survivor_member = batch(item, 4, 7, 12, 1, 1);
    survivor_member.pending_damage = loss.pending_damage.clone();
    survivor_member.preimage = Some(preimage(1, vec![survivor.clone()]));
    let mut again = Outbox::<()>::default();
    assert_eq!(commit(&tx, &mut again, &survivor_member).await.unwrap(), LossProof::Committed { preimage: survivor_member.preimage.clone() });
    assert_eq!(commit(&tx, &mut again, &survivor_member).await.unwrap(), LossProof::Committed { preimage: survivor_member.preimage.clone() });
    assert!(tx.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().is_none());
    assert_eq!(crate::db::outbox::tests::split(again).1.len(), 2);
    tx.rollback().await.unwrap();
}

/// A rejected actor step must not pass as a replay while the actor still owns the
/// token: only a token it no longer owns may be silent.
#[test]
fn a_rejected_step_fails_while_the_token_is_still_owned() {
    use crate::space::combat::squadron::LossResume;
    assert!(super::replay_outcome(LossResume::Owned).is_err());
    assert!(matches!(super::replay_outcome(LossResume::Resolved), Ok(false)));
}

/// An empty captured set is never a complete receipt: nothing was captured, so
/// nothing can prove the attempt settled.
#[test]
fn an_empty_batch_is_never_a_complete_receipt() {
    assert_eq!(super::classify(0, 0), super::Receipts::None);
    assert_eq!(super::classify(0, 2), super::Receipts::None);
    assert_eq!(super::classify(1, 2), super::Receipts::Partial);
    assert_eq!(super::classify(2, 2), super::Receipts::Complete);
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated database"]
async fn admitted_loss_settles_once_and_a_later_claim_keeps_the_token() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = std::sync::Arc::new(crate::sde::load(&db).await.unwrap());
    // A real account and character own every resource this scenario creates.
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let (account, owner) = (fixture.account, fixture.character);
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    let (cleanup_db, cleanup_world) = (db.clone(), world.clone());
    // Every created resource id is recorded the moment it exists, so teardown never
    // has to infer it from rows a commit may have deleted.
    let created = std::sync::Arc::new(std::sync::Mutex::new(Vec::<i64>::new()));
    let cleanup_ids = created.clone();
    let outcome = crate::tests::catch_scenario(async move {
    db.execute("INSERT INTO game.lua_content_versions (namespace, version, schema_version, compiler_identity, fingerprint) VALUES ('fighters','1/digest',1,'fighters-policy-v1',decode(repeat('00',32),'hex')) ON CONFLICT DO NOTHING", &[]).await.unwrap();
    let kind = sde.types.iter().find(|kind| kind.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && kind.attribute(infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY).unwrap_or(0.0) > 0.0).unwrap().type_id;
    let item = infinity_storage::dao::items::creation::positioned(&db, kind, owner, 1, [0.0; 3]).await.unwrap();
    infinity_core::poison::lock_or_exit(created.lock()).push(item);
    let carrier = infinity_storage::dao::items::creation::positioned(&db, kind, owner, 1, [0.0; 3]).await.unwrap();
    infinity_core::poison::lock_or_exit(created.lock()).push(carrier);
    let source_ship = infinity_storage::dao::items::creation::positioned(&db, kind, owner, 1, [0.0; 3]).await.unwrap();
    infinity_core::poison::lock_or_exit(created.lock()).push(source_ship);
    infinity_storage::dao::fighters::insert(&db, &infinity_storage::dao::fighters::Squadron { item_id: item, content_namespace: "fighters".into(), content_version: "1/digest".into(), roster_generation: 1, controller_ship_id: None, controller_character_id: None, control_epoch: 0, state: "READY".into(), revision: 0 }).await.unwrap();
    infinity_storage::dao::fighters::members::insert(&db, &infinity_storage::dao::fighters::members::Member { squadron_id: item, roster_generation: 1, ordinal: 0, member_incarnation: 11, shield: 1.0, checkpoint_revision: 0 }).await.unwrap();
    infinity_storage::dao::fighters::members::insert(&db, &infinity_storage::dao::fighters::members::Member { squadron_id: item, roster_generation: 1, ordinal: 1, member_incarnation: 12, shield: 1.0, checkpoint_revision: 0 }).await.unwrap();
    db.execute("UPDATE game.items SET quantity=2 WHERE item_id=$1", &[&item]).await.unwrap();
    world.system(1).await.unwrap();
    let admitted = world.with(1, { let item = item; let kind = kind; let sde = sde.clone(); let owner = owner; let source_ship = source_ship; move |system| {
        let mut ball = crate::space::Ball { id: source_ship, type_id: kind, owner_id: owner, corp_id: 1, alliance_id: -1, char_id: Some(owner), signature_radius: None, mode: crate::space::MODE_STOP, radius: 1.0, mass: 1.0, max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: [0.0; 3], vel: [0.0; 3], goto: [0.0; 3], follow_id: 0, old_pos: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None, follow_range: 0.0, free: true, global: false, massive: false, interactive: true, warp: crate::space::WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0, slim: Vec::new() };
        system.add_persistent_ship(ball.clone());
        ball.id = item; ball.char_id = None; ball.interactive = false;
        system.add_persistent_ship(ball);
        let good = crate::services::fit::Fit::for_space_type(sde.clone(), kind, Vec::new());
        let stats = crate::services::combat::groups_health::ShipStats::from_fit(&good.dogma, infinity_dogma::Key::Ship);
        system.install_condition(source_ship, crate::services::combat::groups_health::Condition { now: stats.max, stats: stats.clone(), shield_at: infinity_core::time::filetime_now() }, good);
        let squadron_fit = crate::services::fit::Fit::for_space_type(sde, kind, Vec::new());
        let admission = system.admit_squadron(item, crate::space::fighters::SquadronPlacement::ExistingPersistent).unwrap();
        system.install_squadron(admission, crate::space::fighters::tests::prepared(crate::space::fighters::tests::squadron(vec![crate::space::fighters::tests::member(0, 11, 1, 0, stats.max[0], stats.max[0], stats.resonance[0]), crate::space::fighters::tests::member(1, 12, 1, 0, stats.max[0], stats.max[0], stats.resonance[0])]).unwrap(), squadron_fit, infinity_dogma::Key::Ship).unwrap());
        let activation = crate::space::targeting::next_generation();
        let facts = system.prepare_combat_source(source_ship, None, None, None, infinity_service::facts::FactOrigin::Natural, activation, 1, 1, |_| true).unwrap();
        let admitted = system.apply_damage(item, [f64::MAX, 0.0, 0.0, 0.0], crate::services::combat::damage::DamageSource { facts: Some(facts), ..Default::default() }, false).unwrap().unwrap().member_loss.unwrap();
        assert!(admitted.members[0].shield > 0.0 && admitted.pending_damage.is_some());
        admitted
    } }).await.unwrap();
    // The carrier control and tube the squadron left, with a real nonzero tube flag.
    db.execute("UPDATE game.fighter_squadrons SET controller_ship_id=$2, controller_character_id=$3 WHERE item_id=$1", &[&item, &carrier, &owner]).await.unwrap();
    db.execute("INSERT INTO game.fighter_tubes (controller_ship_id, tube_flag, squadron_id, class, task, phase, generation, revision) VALUES ($1, 159, $2, 'LIGHT', NULL, 'INSPACE', 1, 0)", &[&carrier, &item]).await.unwrap();
    let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(owner, tx);
    db.execute("INSERT INTO game.fighter_member_losses (squadron_id, roster_generation, member_incarnation, ordinal, settled_at) VALUES ($1,1,11,9,$2)", &[&item, &admitted.settled_at]).await.unwrap();
    let unknown = super::settle(db.clone(), world.clone(), 1, admitted.clone()).await;
    assert!(unknown.is_err());
    // No damage fact is journaled before a successful commit.
    assert!(journals(&db, item).await.is_empty());
    let survivor = world.with(1, { let item = item; let source_ship = source_ship; move |system| {
        let activation = crate::space::targeting::next_generation();
        let facts = system.prepare_combat_source(source_ship, None, None, None, infinity_service::facts::FactOrigin::Natural, activation, 2, 1, |_| true).unwrap();
        system.apply_damage(item, [1.0, 0.0, 0.0, 0.0], crate::services::combat::damage::DamageSource { facts: Some(facts), ..Default::default() }, false).unwrap();
        let (_, live, front) = crate::space::combat::squadron::projection(system, item).unwrap();
        assert_eq!(live, 1);
        assert!(front > 0.0 && front < 1.0);
        assert!(system.ball(item).unwrap().slim.iter().all(|(key, _)| *key != "fighter.squadronSize"));
        front
    } }).await.unwrap();
    let claimed = world.with(1, |system| crate::space::combat::squadron::claim_member_losses(system)).await.unwrap();
    assert_eq!((claimed[0].1.token, claimed[0].1.generation), (admitted.token, admitted.generation));
    let claimed_preimage = claimed[0].1.preimage.clone().expect("the settle captured the durable preimage");
    assert_eq!(claimed_preimage.binding.tube_flag, Some(159));
    assert_eq!(claimed_preimage.binding.controller_character_id, Some(owner));
    assert_eq!(claimed_preimage.item.quantity, 2);
    db.execute("DELETE FROM game.fighter_member_losses WHERE squadron_id=$1 AND member_incarnation=11", &[&item]).await.unwrap();
    assert_eq!(db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("quantity"), 2);
    super::settle(db.clone(), world.clone(), 1, claimed[0].1.clone()).await.unwrap();
    let committed = journals(&db, item).await;
    assert!(!committed.is_empty());
    assert_eq!(committed.len(), admitted.pending_damage.as_ref().unwrap().amounts.iter().filter(|amount| amount.occurrences() > 0).count());
    // Quantity drops once, the surviving member keeps the later hit, and the ball is not removed yet.
    world.with(1, { let item = item; move |system| {
        let (terminal, live, front) = crate::space::combat::squadron::projection(system, item).unwrap();
        assert!(!terminal && live == 1);
        assert_eq!(front, survivor);
        assert_eq!(system.ball(item).unwrap().health[0], survivor);
        assert_eq!(system.ball(item).unwrap().slim.iter().find(|(key, _)| *key == "fighter.squadronSize").unwrap().1.as_int(), Some(1));
        assert!(system.ball(item).is_some() && system.combat_phase(item).is_some());
    } }).await.unwrap();
    // A clone taken before the capture replays from durable receipts alone: no capture,
    // no second decrement, no second fact.
    super::settle(db.clone(), world.clone(), 1, admitted.clone()).await.unwrap();
    assert_eq!(journals(&db, item).await, committed);
    assert_eq!(db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("quantity"), 1);
    super::settle(db.clone(), world.clone(), 1, claimed[0].1.clone()).await.unwrap();
    // A replay keeps the same durable identities and never writes the fact twice.
    assert_eq!(journals(&db, item).await, committed);
    assert_eq!(db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("quantity"), 1);
    assert_eq!(notices.try_recv().unwrap(), ("OnInSpaceSquadronSizeChanged".to_string(), vec![marshal::Value::Int(item), marshal::Value::Int(1)]));
    assert!(notices.try_recv().is_err());
    // The last member is admitted by the same runner; only its COMMIT removes the ball.
    let final_batch = world.with(1, { let item = item; let source_ship = source_ship; move |system| {
        let activation = crate::space::targeting::next_generation();
        let facts = system.prepare_combat_source(source_ship, None, None, None, infinity_service::facts::FactOrigin::Natural, activation, 3, 1, |_| true).unwrap();
        let opened = system.apply_damage(item, [f64::MAX, 0.0, 0.0, 0.0], crate::services::combat::damage::DamageSource { facts: Some(facts), ..Default::default() }, false).unwrap().unwrap().member_loss.unwrap();
        let (terminal, live, _) = crate::space::combat::squadron::projection(system, item).unwrap();
        assert!(!terminal && live == 0);
        assert!(system.ball(item).is_some() && system.combat_phase(item).is_some());
        opened
    } }).await.unwrap();
    assert_eq!(db.query_one("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get::<_, i64>("quantity"), 1);
    assert!(super::settle(db.clone(), world.clone(), 1, final_batch).await.is_ok());
    world.with(1, { let item = item; move |system| {
        assert!(system.ball(item).is_none() && system.combat_phase(item).is_none());
    } }).await.unwrap();
    assert_eq!(notices.try_recv().unwrap(), ("OnInSpaceSquadronSizeChanged".to_string(), vec![marshal::Value::Int(item), marshal::Value::Int(0)]));
    assert_eq!(notices.try_recv().unwrap(), ("OnFighterRemovedFromController".to_string(), vec![marshal::Value::Int(item), marshal::Value::Int(159)]));
    assert!(notices.try_recv().is_err());
    assert!(db.query_opt("SELECT item_id FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().is_none());
    assert!(db.query_opt("SELECT squadron_id FROM game.fighter_member_losses WHERE squadron_id=$1 LIMIT 1", &[&item]).await.unwrap().is_some());
    assert!(db.query_opt("SELECT squadron_id FROM game.fighter_tubes WHERE squadron_id=$1", &[&item]).await.unwrap().is_none());
    }).await;
    // Teardown uses the recorded ids, never a query for surviving rows: the terminal
    // COMMIT deletes the squadron item, and the source ship has no row to infer from.
    let ids: Vec<i64> = infinity_core::poison::lock_or_exit(cleanup_ids.lock()).clone();
    for id in &ids { cleanup_world.remove_ball(1, *id).await; }
    cleanup_world.unregister_pilot_generation(owner, None);
    cleanup_fighter_loss_fixture(&cleanup_db, account, owner, &ids).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}

/// Removes every database row this fixture created, on the normal and on the panic
/// path. The shared system keeps running; only fixture resources are deleted.
async fn cleanup_fighter_loss_fixture(db: &crate::db::Db, account: i64, character: i64, ids: &[i64]) {
    let ids: Vec<i64> = ids.to_vec();
    let progress_subjects = [account, character];
    let progress_characters = [character];
    db.execute("DELETE FROM game.progress_events WHERE kind='DamageApplied' AND (payload->'DamageApplied'->'target'->>'item_id')::bigint = ANY($1)", &[&ids]).await.unwrap();
    db.execute("DELETE FROM game.fighter_member_losses WHERE squadron_id = ANY($1)", &[&ids]).await.unwrap();
    db.execute("DELETE FROM game.fighter_tubes WHERE controller_ship_id = ANY($1) OR squadron_id = ANY($1)", &[&ids]).await.unwrap();
    db.transaction(|tx, _: &mut ()| {
        let progress_subjects = progress_subjects;
        let progress_characters = progress_characters;
        Box::pin(async move { crate::services::tests::fixture::cleanup_progress(tx, &progress_subjects, &progress_characters).await })
    }, |(), ()| async move { Ok(()) }).await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id = ANY($1)", &[&ids]).await.unwrap();
    db.execute("DELETE FROM game.characters WHERE character_id=$1", &[&character]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&account]).await.unwrap();
}
