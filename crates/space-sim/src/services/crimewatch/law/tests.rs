//! Rare-law tests. The private unit tests pin the disposition truth table and
//! the attempt latch; the database-backed tests are the shared risk source for
//! the fenced cold read, the owned cancellation seal, the gate publication, the
//! committed-facts proof and the typed refusal of an unprovable owner. They use
//! the existing scenario fixtures and are ignored by default, like the other
//! focused homes in this crate.

use super::*;

impl LawReceipt {
    /// Resolve every claim this receipt still holds, in the current task. The
    /// cancellation oracle awaits this so the exact owned cleanup completes
    /// before anything downstream observes the records. Production roots own
    /// their cancellation instead; this is test-only and lives here.
    async fn cancel(mut self) {
        if self.closed || self.claims.is_empty() {
            self.closed = true;
            return;
        }
        let claims = std::mem::take(&mut self.claims);
        let token = self.token;
        let written = self.written();
        self.closed = true;
        let Some(world) = self.owner.take() else {
            tracing::warn!(target: "infinity_server::services::crimewatch::law::tests", token, held = claims.len(), "rare law receipt cancelled without an owner; records left held");
            return;
        };
        seal_claims(world, token, written, claims).await;
    }
}

#[test]
fn an_unwritten_uncommitted_attempt_restores() {
    assert_eq!(disposition(false, false), Disposition::Restored);
}

#[test]
fn a_written_uncommitted_attempt_proves() {
    assert_eq!(disposition(false, true), Disposition::Proved);
}

#[test]
fn a_committed_attempt_proves_even_after_a_dispatch_error() {
    assert_eq!(disposition(true, true), Disposition::Proved);
    assert_eq!(disposition(true, false), Disposition::Proved);
}

#[test]
fn the_attempt_latch_reports_exactly_what_the_operation_set() {
    let attempt = crate::space::combat::law::LawAttempt::new();
    assert_eq!(disposition(attempt.committed(), attempt.written()), Disposition::Restored);
    attempt.mark_written();
    assert_eq!(disposition(attempt.committed(), attempt.written()), Disposition::Proved);
    attempt.mark_committed();
    assert_eq!(disposition(attempt.committed(), attempt.written()), Disposition::Proved);
}

/// The fenced cold read returns the committed owner in one transaction, and the
/// exact value it returns binds to the resident record.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn cold_inputs_returns_the_committed_owner_under_one_fence() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let (world, ship, _ship_type, system, _membership, inputs) = resident(&db, me).await;
        match &inputs.owner {
            OwnerKind::Character { character, corporation, security, .. } => {
                assert_eq!(*character, me);
                assert!(*corporation > 0, "the committed corporation row is read");
                assert!(security.confirmed().is_some(), "the fenced read publishes a confirmed scalar");
            }
            other => panic!("expected the character owner, got {other:?}"),
        }
        world.remove_ball(system, ship).await;
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A cancelled waiter resolves its acknowledged records through the same owned
/// cleanup the drop path uses: the record becomes cold-bindable again
/// (Unavailable) instead of staying Held, and the cancellation is not treated
/// as actor retirement.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_cancelled_waiter_seals_its_claim_instead_of_leaking_it() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let (world, ship, ship_type, system, membership, _inputs) = resident(&db, me).await;

        let receipt = acknowledge(&world, crate::space::targeting::next_generation(), &crate::space::combat::law::LawScope {
            characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
        }).await.unwrap();
        receipt.cancel().await;

        // Cold bind only succeeds on a record that is Unavailable, so the
        // successful rebind is the observable proof that cancellation sealed it.
        let inputs = cold_inputs(&world, world.sde(), me, ship_type).await.unwrap();
        assert!(world.with(system, move |s| s.bind_cold_law(ship, membership, inputs)).await == Some(true),
            "a cancelled waiter left its claim held");
        let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let (complete_tx, complete_rx) = tokio::sync::oneshot::channel();
        let body_db = db.clone();
        let body_world = world.clone();
        let waiter = tokio::spawn(async move {
            owned(async move {
                let scope = crate::space::combat::law::LawScope {
                    characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
                };
                let receipt = match acknowledge(&body_world, crate::space::targeting::next_generation(), &scope).await {
                    Ok(receipt) => receipt,
                    Err(error) => {
                        let _ = accepted_tx.send(false);
                        let _ = complete_tx.send(None);
                        return Err(error);
                    }
                };
                let _ = accepted_tx.send(true);
                let _ = release_rx.await;
                let attempt = receipt.attempt();
                let now = infinity_core::time::filetime_now();
                let written = body_db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
                    outbox.law_attempt(attempt.clone());
                    let attempt = attempt.clone();
                    Box::pin(async move {
                        attempt.mark_written();
                        infinity_storage::dao::wars::create(tx, me, me + 1_000_000, now, now + 3_600).await.map_err(db_err)
                    })
                }, |value, _| async { Ok::<Option<infinity_storage::dao::wars::War>, CallError>(value) }).await;
                let committed = receipt.committed();
                let proved = receipt.prove(&body_db, &body_world).await;
                let _ = complete_tx.send(Some((written, committed, proved)));
                Ok::<(), CallError>(())
            }).await
        });
        let accepted = accepted_rx.await.unwrap_or(false);
        waiter.abort();
        let cancelled = waiter.await.is_err_and(|error| error.is_cancelled());
        let _ = release_tx.send(());
        let completed = complete_rx.await.ok().flatten();
        let (written, committed, proved) = completed.expect("the owned operation completed");
        let war = written.unwrap().expect("the owned transaction wrote a war");
        let durable = infinity_storage::dao::wars::by_owners(&db, &[me]).await.unwrap().into_iter().any(|row| row.war_id == war.war_id);
        let scope = crate::space::combat::law::LawScope {
            characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
        };
        let claims = world.with(system, move |s| s.hold_law(crate::space::targeting::next_generation(), &scope)).await.unwrap();
        let current = claims.iter().any(|(claim, inputs)| claim.item == ship && claim.membership == membership
            && inputs.wars.iter().any(|interval| interval.war_id == war.war_id));
        let mut restored = true;
        for (claim, inputs) in claims {
            restored &= world.with(system, move |s| s.restore_law(claim.item, claim.membership, claim.token, inputs)).await == Some(true);
        }
        db.execute("DELETE FROM game.wars WHERE war_id=$1", &[&war.war_id]).await.unwrap();
        assert!(accepted && cancelled, "the accepted owned operation outlives its cancelled waiter");
        assert!(committed && proved && durable && current && restored, "the owned transaction committed and installed current law on the original record");
        world.remove_ball(system, ship).await;
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A security write stores exactly the value its transaction returned under a
/// version a stale writer can no longer replace.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_security_write_publishes_exactly_once_under_its_gate() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let owner = SecurityOwner::acquire(me).await.unwrap();
        let fact = owner.fact();
        let writer = owner.writer();
        let value = crate::services::crimewatch::shift_security(
            &db, &mut crate::db::outbox::Outbox::<serde_json::Value>::default(), &writer, me, 0.5, 10.0).await.unwrap();
        assert!(owner.publish(value));
        assert_eq!(fact.confirmed(), Some(value));
        // A stale odd reservation cannot replace the newer even publication.
        assert!(!fact.begin(1));
        assert_eq!(fact.confirmed(), Some(value));
        // A second acquisition for the same character upgrades the same fact:
        // without the weak registration a fresh fact could not begin the
        // reserved odd version and this acquisition would fail.
        let second = SecurityOwner::acquire(me).await.unwrap();
        // While the second owner holds the odd version the original handle
        // answers nothing: the shared fact is unresolved, not a stale value.
        assert_eq!(fact.confirmed(), None);
        // The second write publishes a real value onto that same fact.
        let writer = second.writer();
        let value2 = crate::services::crimewatch::shift_security(
            &db, &mut crate::db::outbox::Outbox::<serde_json::Value>::default(), &writer, me, 0.5, 10.0).await.unwrap();
        assert!(second.publish(value2));
        assert_eq!(fact.confirmed(), Some(value2));
        // The earlier odd still cannot replace the newer even publication.
        assert!(!fact.begin(1));
        assert_eq!(fact.confirmed(), Some(value2));
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A second connection re-acquiring the same character's gate really waits: the
/// pinned acquisition polls `Pending` while the first owner holds the odd
/// version, then publishes a second real value the first handle observes.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_second_connection_waits_on_the_gate_and_publishes_the_next_value() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let owner = SecurityOwner::acquire(me).await.unwrap();
        let fact = owner.fact();
        let writer = owner.writer();
        let value = crate::services::crimewatch::shift_security(
            &db, &mut crate::db::outbox::Outbox::<serde_json::Value>::default(), &writer, me, 0.5, 10.0).await.unwrap();
        // The real acquisition future is polled while the first owner holds the
        // gate: it registers on the publication mutex and cannot complete.
        let mut second = std::pin::pin!(SecurityOwner::acquire(me));
        std::future::poll_fn(|cx| {
            assert!(second.as_mut().poll(cx).is_pending(), "the second acquisition waits on the held gate");
            std::task::Poll::Ready(())
        }).await;
        assert!(owner.publish(value));
        assert_eq!(fact.confirmed(), Some(value));
        // The same future resumes on the released gate and upgrades the same fact.
        let second = second.await.unwrap();
        assert_eq!(fact.confirmed(), None, "the second owner holds the next odd version");
        // A second real connection performs the next shift through that writer.
        let second_db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let second_writer = second.writer();
        let value2 = crate::services::crimewatch::shift_security(
            &second_db, &mut crate::db::outbox::Outbox::<serde_json::Value>::default(), &second_writer, me, 0.5, 10.0).await.unwrap();
        assert!(second.publish(value2));
        assert_eq!(fact.confirmed(), Some(value2), "the first handle observes the second publication");
        assert!(!fact.begin(1), "a stale odd cannot replace the newer even publication");
        assert_eq!(fact.confirmed(), Some(value2));
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A cold read cannot install law from before an overlapping rare write: its
/// real future waits on the law write fence, then observes the committed war.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_cold_read_waits_for_an_overlapping_rare_write_and_sees_its_commit() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let (world, ship, ship_type, system, membership, _inputs) = resident(&db, me).await;
        let token = crate::space::targeting::next_generation();
        let scope = crate::space::combat::law::LawScope {
            characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
        };
        assert!(world.with(system, move |s| {
            let claims = s.hold_law(token, &scope);
            claims.iter().any(|(claim, _)| claim.item == ship && claim.membership == membership)
                && s.abandon_law(ship, membership, token)
        }).await == Some(true), "the same resident record becomes cold-bindable");
        // The rare write fence is the same primitive the roots hold while they
        // acknowledge and commit; the real cold future registers on its read side.
        let guard = fence(&world).write_owned().await;
        let mut cold = std::pin::pin!(async {
            let _cold = LawCold::acquire(&world).await;
            let inputs = cold_inputs(&world, world.sde(), me, ship_type).await.unwrap();
            let bind = inputs.clone();
            assert!(world.with(system, move |s| s.bind_cold_law(ship, membership, bind)).await == Some(true),
                "the fenced cold read binds the same resident record");
            inputs
        });
        std::future::poll_fn(|cx| {
            assert!(cold.as_mut().poll(cx).is_pending(), "the cold read waits on the rare write fence");
            std::task::Poll::Ready(())
        }).await;
        // A real mutating transaction with the canonical rare lock order commits
        // while the fence is held.
        let now = infinity_core::time::filetime_now();
        let war = db.transaction(|tx, _: &mut crate::db::outbox::Outbox| {
            Box::pin(async move {
                infinity_storage::dao::wars::lock_owners(tx, &[me]).await.map_err(db_err)?;
                assert!(infinity_storage::dao::corporations::registry::lock_admission(tx, &[], &[], &[me]).await.map_err(db_err)?,
                    "the canonical admission fence holds for the committed mutation");
                infinity_storage::dao::wars::create(tx, me, me + 1_000_000, now, now + 3_600).await.map_err(db_err)
            })
        }, |value, _| async move { Ok::<Option<infinity_storage::dao::wars::War>, CallError>(value) }).await
            .unwrap().expect("the committed war row");
        drop(guard);
        let inputs = cold.await;
        assert!(inputs.wars.iter().any(|interval| interval.war_id == war.war_id),
            "the fenced cold read observes the committed war, never the pre-commit facts");
        db.execute("DELETE FROM game.wars WHERE war_id=$1", &[&war.war_id]).await.unwrap();
        world.remove_ball(system, ship).await;
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// One client and one hull with confirmed cold law, in the world that client
/// owns. `docked` keeps the character at the fixture's own SDE station through
/// the production docking write, so a root that requires a docked member runs
/// against a real location instead of a forged column; the resident cases keep
/// the space location the other risk fixtures expect.
async fn settled(db: &crate::db::Db, character: i64, docked: bool) -> (crate::client::Client, std::sync::Arc<World>, i64, i32, i64, u64, crate::space::combat::law::LawInputs) {
    let (client, _peer) = crate::services::tests::client(db.clone(), character).await;
    let world = client.world.clone();
    let sde = client.sde.clone();
    let home = if docked {
        let station = sde.map.stations()
            .find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some())
            .expect("a coherent station");
        Some((station.station_id, station.solar_system_id.unwrap(), station.constellation_id.unwrap(), station.region_id.unwrap()))
    } else { None };
    let system = match home {
        Some((_, system, _, _)) => system,
        None => sde.map.systems()
            .find(|s| s.security.is_some_and(|x| x >= infinity_config::game().crimewatch.highsec_threshold))
            .expect("a high-sec system").solar_system_id,
    };
    let ship_type = sde.types.iter()
        .find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_SHIP)).expect("a ship type").type_id;
    let ship = infinity_storage::dao::items::creation::positioned(db, ship_type, character, system, [0.0; 3]).await.unwrap();
    match home {
        Some((station, system, constellation, region)) => {
            infinity_storage::dao::characters::selection::set_ship(db, character, ship).await.unwrap();
            let current = infinity_storage::dao::characters::ship::current(db, character).await.unwrap().unwrap();
            assert!(infinity_storage::dao::characters::ship::set_medical_destination(db, character, current.ship.unwrap(), current.station, system, ship, Some(station), system, constellation, region).await.unwrap(),
                "the character docks at a real station");
        }
        None => {
            let location = sde.map.system(system).unwrap();
            infinity_storage::dao::characters::ship::location(db, character, system,
                location.constellation_id.unwrap(), location.region_id.unwrap()).await.unwrap();
            infinity_storage::dao::characters::selection::set_ship(db, character, ship).await.unwrap();
        }
    }
    crate::services::effects::tests::fixture::admit(db, &world, system,
        crate::services::effects::tests::fixture::ball(ship, ship_type, character, Some(character), 0.0)).await;
    let membership = world.with(system, move |s| s.combat_membership_generation(ship)).await.unwrap().unwrap();
    let inputs = cold_inputs(&world, world.sde(), character, ship_type).await.unwrap();
    let bind = inputs.clone();
    assert!(world.with(system, move |s| s.bind_cold_law(ship, membership, bind)).await.unwrap(),
        "the hull cold-binds its confirmed law");
    (client, world, ship, ship_type, system, membership, inputs)
}

/// Bring up one character plus a resident hull in a high-sec actor and confirm
/// its cold law. Shared by the database risk cases in this file.
async fn resident(db: &crate::db::Db, character: i64) -> (std::sync::Arc<World>, i64, i32, i64, u64, crate::space::combat::law::LawInputs) {
    let (_client, world, ship, ship_type, system, membership, inputs) = settled(db, character, false).await;
    (world, ship, ship_type, system, membership, inputs)
}

/// A committed rare mutation whose post-commit dispatch returns an error still
/// proves the facts it committed: the caller receives the error, the latch saw
/// COMMIT, and the record is installed Current with the committed war.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_committed_dispatch_error_installs_current_facts_and_reports_the_error() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let (world, ship, _ship_type, system, _membership, _inputs) = resident(&db, me).await;
        let scope = crate::space::combat::law::LawScope {
            characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
        };
        let receipt = acknowledge(&world, crate::space::targeting::next_generation(), &scope).await.unwrap();
        let attempt = receipt.attempt();
        let now = infinity_core::time::filetime_now();
        let dispatch_error = db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            Box::pin(async move {
                attempt.mark_written();
                infinity_storage::dao::wars::create(tx, me, me + 1_000_000, now, now + 3_600).await.map_err(db_err)
            })
        }, |_value, _outbox| async {
            Err::<Option<infinity_storage::dao::wars::War>, CallError>(
                infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE))
        }).await;
        assert!(dispatch_error.is_err(), "the post-commit dispatch error reaches the caller");
        assert!(receipt.committed(), "the synchronous latch observed COMMIT before the dispatch error");
        assert!(receipt.prove(&db, &world).await, "a committed attempt proves the facts it committed");

        let committed = infinity_storage::dao::wars::by_owners(&db, &[me]).await.unwrap()
            .into_iter().filter(|war| !matches!(war.state, infinity_storage::dao::wars::State::Ended))
            .next().expect("the committed war row is durable");
        let again = world.with(system, move |s| s.hold_law(crate::space::targeting::next_generation(), &scope)).await.unwrap();
        assert_eq!(again.len(), 1, "the resident hull was held");
        assert!(again[0].1.wars.iter().any(|interval| interval.war_id == committed.war_id),
            "the installed record carries the committed war, never the prior inputs");
        let (claim, current) = again.into_iter().next().unwrap();
        assert!(world.with(system, move |s| s.restore_law(claim.item, claim.membership, claim.token, current)).await.unwrap());
        db.execute("DELETE FROM game.wars WHERE war_id=$1", &[&committed.war_id]).await.unwrap();
        world.remove_ball(system, ship).await;
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A committed rare mutation publishes the facts it committed. After COMMIT the
/// proof installs `Current` inputs that contain the new war; the prior inputs
/// captured by the acknowledgement are never put back.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_committed_mutation_installs_the_committed_facts_not_the_prior_law() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let me = fixture.character;
        let (world, ship, _ship_type, system, membership, prior) = resident(&db, me).await;
        assert!(prior.wars.is_empty(), "the fixture starts with no war against the pilot");

        let scope = crate::space::combat::law::LawScope {
            characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
        };
        let receipt = acknowledge(&world, crate::space::targeting::next_generation(), &scope).await.unwrap();
        let attempt = receipt.attempt();
        let now = infinity_core::time::filetime_now();
        // The committed business mutation: a real war row the hull must know.
        let war = db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
            outbox.law_attempt(attempt.clone());
            Box::pin(async move {
                infinity_storage::dao::wars::create(tx, me, me + 1_000_000, now, now + 3_600).await.map_err(db_err)
            })
        }, |value, _| async move { Ok::<Option<infinity_storage::dao::wars::War>, CallError>(value) }).await.unwrap()
            .expect("the committed war row");
        assert!(receipt.prove(&db, &world).await, "a committed mutation proves the facts it committed");

        // Read the installed slot back through the acknowledgement API: a new
        // hold returns the inputs currently installed on the record.
        let again = world.with(system, { let scope = scope.clone(); move |s| s.hold_law(crate::space::targeting::next_generation(), &scope) }).await.unwrap();
        assert_eq!(again.len(), 1, "the resident hull was held");
        assert!(again[0].1.wars.iter().any(|interval| interval.war_id == war.war_id),
            "the installed record carries the committed war, never the prior inputs");
        let (claim, current) = again.into_iter().next().unwrap();
        assert!(world.with(system, move |s| s.restore_law(claim.item, claim.membership, claim.token, current)).await.unwrap());
        let mut config = crate::tests::database::test_database();
        config.pool_size = 1;
        config.schema_on_start = false;
        let fault_db = crate::db::Db::connect(&config).await.unwrap();
        let mut second_war = None;
        let fault_result = crate::tests::catch_scenario(async {
            fault_db.execute("SET default_transaction_read_only = on", &[]).await.unwrap();
            let receipt = acknowledge(&world, crate::space::targeting::next_generation(), &scope).await.unwrap();
            let attempt = receipt.attempt();
            second_war = db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
                outbox.law_attempt(attempt.clone());
                let attempt = attempt.clone();
                Box::pin(async move {
                    attempt.mark_written();
                    infinity_storage::dao::wars::create(tx, me, me + 2_000_000, now, now + 3_600).await.map_err(db_err)
                })
            }, |value, _| async { Ok::<Option<infinity_storage::dao::wars::War>, CallError>(value) }).await.unwrap();
            assert!(second_war.is_some(), "the second war was written");
            assert!(receipt.committed() && receipt.written(), "the real business write committed");
            assert!(!receipt.prove(&fault_db, &world).await, "the read-only proof transaction fails");
            let sealed = world.with(system, move |s| (s.combat_membership_generation(ship) == Some(membership), s.law_is_unavailable(ship))).await.unwrap();
            assert_eq!(sealed, (true, true), "the original record is sealed after the proof error");
        }).await;
        fault_db.execute("SET default_transaction_read_only = off", &[]).await.unwrap();
        drop(fault_db);
        if let Some(war) = second_war {
            db.execute("DELETE FROM game.wars WHERE war_id=$1", &[&war.war_id]).await.unwrap();
        }
        db.execute("DELETE FROM game.wars WHERE war_id=$1", &[&war.war_id]).await.unwrap();
        if let Err(panic) = fault_result { std::panic::resume_unwind(panic); }
        world.remove_ball(system, ship).await;
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

/// A committed attempt whose post-commit dispatch returns an error still marks
/// the latch, so the root proves current facts instead of restoring old law.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn a_committed_attempt_marks_its_latch_before_a_failing_dispatch() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let attempt = crate::space::combat::law::LawAttempt::new();
    let error = db.transaction(|_tx, outbox: &mut crate::db::outbox::Outbox| {
        let attempt = attempt.clone();
        Box::pin(async move {
            outbox.law_attempt(attempt);
            Ok::<(), CallError>(())
        })
    }, |(), _| async { Err::<(), CallError>(infinity_service::call::notify_error(infinity_core::messages::crimewatch::SAFETY_UNAVAILABLE)) }).await;
    assert!(error.is_err(), "the dispatch error reaches the caller");
    assert!(attempt.committed(), "COMMIT happened and the outbox latched it before dispatch");
    assert!(!attempt.written(), "nothing in this attempt reached a persistent statement");
    assert_eq!(disposition(attempt.committed(), attempt.written()), Disposition::Proved,
        "a committed attempt proves current facts, it never restores old law");
}

/// An owner that is neither a character, a player corporation, a startup NPC
/// corporation nor the unowned sentinel cannot be proved. The fenced cold read
/// refuses with the typed unavailability; it never invents an identity.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn cold_inputs_refuses_an_unprovable_owner_without_inventing_identity() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = std::sync::Arc::new(crate::sde::load(&db).await.unwrap());
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    // A positive id that is not a character, not a player corporation, not an
    // NPC corporation and not the unowned sentinel.
    let unknown = i64::MAX - 7;
    let error = cold_inputs(&world, &sde, unknown, 0).await.err().expect("an unknown owner is refused");
    assert!(is_unavailable(&error), "the refusal is the typed unavailability, got {error:?}");
}

/// The dissolution root proves both owners it closes. The migrated CEO's hull
/// is re-validated `Current` under the NPC school corporation while the closed
/// corporation's own hull can no longer be proved: the canonical receipt
/// abandons exactly that claim, so the corporation's record stops being
/// `Current`, through the one receipt and without any external acknowledgement.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn dissolution_proves_the_migrated_character_and_seals_the_closed_corporation() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let me = fixture.character;
    // One real player corporation whose only member is the resigning CEO. Its
    // registered station is the fixture's own SDE station, never a literal id.
    let sde = crate::tests::shared_sde(&db).await;
    let station = sde.map.stations()
        .find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some())
        .expect("a coherent station").station_id;
    let corp = infinity_storage::dao::corporations::registry::create(&db, &infinity_storage::dao::corporations::registry::NewCorporation {
        name: &format!("fixture-dissolution-{me}"), ticker: &format!("D{me}"), description: "", url: "",
        tax: 0.0, lp_tax: 0.0, ceo: me, station, recruiting: false, friendly: false,
        shapes: [None; 7], now: 0, member_limit: None,
    }).await.unwrap();
    crate::services::tests::fixture::assign_corporation(&db, me, corp, infinity_core::consts::ROLE_DIRECTOR).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        // The CEO's docked hull and the corporation's own persistent hull both
        // hold confirmed `Current` law before the dissolution.
        let (mut client, world, ship, ship_type, system, _membership, _inputs) = settled(&db, me, true).await;
        let corp_ship = infinity_storage::dao::items::creation::positioned(&db, ship_type, corp, system, [1.0; 3]).await.unwrap();
        crate::services::effects::tests::fixture::admit(&db, &world, system,
            crate::services::effects::tests::fixture::ball(corp_ship, ship_type, corp, None, 1.0)).await;
        let corp_membership = world.with(system, move |s| s.combat_membership_generation(corp_ship)).await.unwrap().unwrap();
        let corp_inputs = cold_inputs(&world, world.sde(), corp, ship_type).await.unwrap();
        assert!(matches!(&corp_inputs.owner, crate::space::combat::law::OwnerKind::PlayerCorporation { corporation, .. } if *corporation == corp),
            "the corporation hull's confirmed law is the corporation itself");
        let bind = corp_inputs.clone();
        assert!(world.with(system, move |s| s.bind_cold_law(corp_ship, corp_membership, bind)).await.unwrap(),
            "the corporation hull cold-binds its confirmed law");
        // Both owners are `Current` and in the dissolution's scope.
        let scope = || crate::space::combat::law::LawScope {
            characters: vec![me], corporations: vec![corp], alliances: Vec::new(), war_owners: Vec::new(),
        };
        let before = world.with(system, { let scope = scope(); move |s| s.hold_law(crate::space::targeting::next_generation(), &scope) }).await.unwrap();
        assert_eq!(before.len(), 2, "the CEO hull and the corporation hull are both current");
        for (claim, inputs) in before {
            assert!(world.with(system, move |s| s.restore_law(claim.item, claim.membership, claim.token, inputs)).await.unwrap());
        }
        // The real root: the CEO resigns through the real corporation service.
        let bound = marshal::Value::Int(corp);
        let args = [marshal::Value::None];
        let kwargs = marshal::Value::None;
        let call = infinity_service::call::Call { request: None, service: "corpRegistry", method: "ResignFromCEO", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&bound) };
        crate::services::corps::dispatch(&mut client, &call).await.expect("corpRegistry routes ResignFromCEO").expect("the dissolution commits");
        let row = infinity_storage::dao::corporations::registry::corporation(&db, corp).await.unwrap().unwrap();
        assert!(row.deleted, "the corporation closed");
        assert_eq!(row.member_count, 0, "the corporation has no members");
        let school = infinity_storage::dao::corporations::registry::character_corp(&db, me).await.unwrap().unwrap();
        assert_ne!(school, corp, "the CEO migrated to the NPC school corporation");
        // The one canonical receipt re-proved the character and abandoned the
        // closed corporation's claim, without any external acknowledgement.
        // A sealed record is not a removed one, so the corporation's combat
        // record must survive the proof.
        // One actor observation of the same record: the exact membership
        // generation captured at its cold bind is still the record's, and its
        // legal slot is sealed, not held and not current. A removed or
        // re-admitted successor cannot satisfy this.
        let sealed = world.with(system, move |s| (s.combat_membership_generation(corp_ship) == Some(corp_membership), s.law_is_unavailable(corp_ship))).await.unwrap();
        assert_eq!(sealed, (true, true), "the corporation's original record survives with its law sealed unavailable");
        let after = world.with(system, { let scope = scope(); move |s| s.hold_law(crate::space::targeting::next_generation(), &scope) }).await.unwrap();
        assert_eq!(after.len(), 1, "only the migrated character hull is still current");
        let (claim, inputs) = after.into_iter().next().unwrap();
        match &inputs.owner {
            crate::space::combat::law::OwnerKind::Character { character, corporation, .. } =>
                assert_eq!((*character, *corporation), (me, school), "the character hull is current under its proved school corporation"),
            other => panic!("the remaining claim is the character hull: {other:?}"),
        }
        assert!(world.with(system, move |s| s.restore_law(claim.item, claim.membership, claim.token, inputs)).await.unwrap());
        world.remove_ball(system, ship).await;
        world.remove_ball(system, corp_ship).await;
    }).await;
    // Cleanup runs whether the scenario passed or panicked: the character is
    // restored to the default corporation, the corporation's own items and row
    // are deleted, and only then is the fixture character removed.
    db.execute("UPDATE game.characters SET corporation_id=1, corp_roles=0 WHERE character_id=$1", &[&me]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE owner_id=$1", &[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corporations WHERE corporation_id=$1", &[&corp]).await.unwrap();
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
