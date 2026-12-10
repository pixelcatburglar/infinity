use crate::services::fit::Fit;
use super::*;
use infinity_core::consts::{dogma::ATTR_MAX_RANGE, FLAG_HI_SLOT_FIRST};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

struct MiningFixture {
    f: Fixture,
    module: i64,
    module_type: i32,
    ore: i32,
    volume: f64,
    rock: i64,
}

impl MiningFixture {
    async fn new(quantity: i64, fraction: f64) -> Self {
        let f = Fixture::new().await;
        let ore = f.sde.types.iter().find(|t| t.category_id == Some(CATEGORY_ASTEROID) && t.volume.is_some_and(|v| v >= 0.01)).unwrap();
        let (ore, volume) = (ore.type_id, ore.volume.unwrap());
        let module_type = f.sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_MODULE)).unwrap().type_id;
        let module = f.db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton,online) VALUES ($1,$2,$3,$4,1,true,true) RETURNING item_id", &[&module_type, &f.owner, &f.ship, &FLAG_HI_SLOT_FIRST]).await.unwrap().get("item_id");
        for (item, attr, value) in [(module, ATTR_MINING_AMOUNT, volume * fraction), (module, ATTR_MAX_RANGE, 10000.0),
            (module, ATTR_CRIT_CHANCE, 0.0), (module, ATTR_WASTE_PROBABILITY, 0.0),
            (f.ship, ATTR_CAPACITY, volume * 10.0), (f.ship, ATTR_GENERAL_MINING_HOLD_CAPACITY, 0.0)] {
            f.set(item, attr, value).await;
        }
        let rock = infinity_storage::dao::asteroids::insert_batch(&f.db, f.system, &[NewAsteroid { field: f.system, type_id: ore, quantity, radius: 1.0, pos: [0.0; 3] }]).await.unwrap()[0].id;
        publish_fixture(&f.db, &f.world, f.system, f.system).await;
        Self { f, module, module_type, ore, volume, rock }
    }

    async fn fit(&self) -> anyhow::Result<Fit> {
        Fit::load_in_space(&self.f.db, &self.f.world, self.f.system, self.f.owner, self.f.ship).await.map_err(|e| anyhow::anyhow!("fit: {e:?}"))
    }

    async fn extract(&self, inputs: crate::services::effects::parameters::MiningInputs, notify: &crate::space::NotifyTx) -> anyhow::Result<Extraction> {
        extract(&self.f.db, &self.f.world, notify, self.f.owner, self.f.ship, self.f.system, inputs, self.module, self.module_type, FLAG_HI_SLOT_FIRST, self.rock).await.map_err(|e| anyhow::anyhow!("extract: {e:?}"))
    }

    async fn snapshot(&self) -> anyhow::Result<(Option<i64>, i64, usize)> {
        let rock = infinity_storage::dao::asteroids::lock(&self.f.db, self.f.system, self.rock, self.ore).await?;
        let items: i64 = self.f.db.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS n FROM game.items WHERE owner_id=$1 AND location_id=$2 AND type_id=$3 AND flag_id=$4", &[&self.f.owner, &self.f.ship, &self.ore, &FLAG_CARGO]).await?.get("n");
        let ledger = crate::dao::mining_ledger::list(&self.f.db, self.f.owner, i64::MIN, i64::MAX).await?.len();
        Ok((rock, items, ledger))
    }

    async fn cleanup(self) {
        let actor = self.f.world.asteroid_actor(self.f.system);
        self.f.db.execute("DELETE FROM game.asteroids WHERE asteroid_id=$1 AND system_id=$2 AND field_id=$3", &[&self.rock, &self.f.system, &self.f.system]).await.unwrap();
        if let Some(actor) = actor {
            if actor.rock_field(self.rock).await == Some(self.f.system) {
                assert!(crate::space::asteroids::publish_depletion(&self.f.world, self.f.system, &actor, self.rock, self.f.system, None, None).await);
            }
        }
        self.f.db.execute("DELETE FROM game.asteroid_fields WHERE field_id=$1 AND system_id=$1", &[&self.f.system]).await.unwrap();
        self.f.cleanup().await;
    }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn stale_module_and_hull_identity_refuse_without_changes() -> anyhow::Result<()> {
    let m = MiningFixture::new(10, 1.0).await;
    let result: anyhow::Result<()> = async {
        let fit = m.fit().await?;
        let inputs = || crate::services::effects::parameters::MiningInputs {
            range: fit.dogma.value(Key::Module(m.module), ATTR_MAX_RANGE),
            values: yield_values(&fit.dogma, Key::Module(m.module)),
            destination: destination(&fit, m.ore).map(|capacity| Some((capacity.flag(), capacity))),
        };
        let (notify, mut direct) = tokio::sync::mpsc::unbounded_channel();
        let missing_target = -1;
        let target = extract(&m.f.db, &m.f.world, &notify, m.f.owner, m.f.ship, m.f.system, inputs(), m.module, m.module_type, FLAG_HI_SLOT_FIRST, missing_target).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
        anyhow::ensure!(!target.repeat && target.outcome == Some(crate::lua::events::ModuleCycleOutcome::TargetLost));
        let source = extract(&m.f.db, &m.f.world, &notify, m.f.owner, -1, m.f.system, inputs(), m.module, m.module_type, FLAG_HI_SLOT_FIRST, missing_target).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
        anyhow::ensure!(!source.repeat && source.outcome.is_none());
        let (pilot, mut notices) = tokio::sync::mpsc::unbounded_channel();
        m.f.world.register_pilot(m.f.owner, pilot);
        let before = m.snapshot().await?;
        let other_type = m.f.sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_MODULE) && t.type_id != m.module_type).unwrap().type_id;
        let changes = [
            "UPDATE game.items SET online=false WHERE item_id=$1",
            "UPDATE game.items SET location_id=location_id+1 WHERE item_id=$1",
            "UPDATE game.items SET flag_id=flag_id+1 WHERE item_id=$1",
            "UPDATE game.items SET owner_id=owner_id+1 WHERE item_id=$1",
            "UPDATE game.items SET singleton=false WHERE item_id=$1",
        ];
        for sql in changes {
            m.f.db.execute(sql, &[&m.module]).await?;
            let rejected = m.extract(inputs(), &notify).await;
            m.f.db.execute("UPDATE game.items SET online=true,location_id=$2,flag_id=$3,owner_id=$4,singleton=true WHERE item_id=$1", &[&m.module, &m.f.ship, &FLAG_HI_SLOT_FIRST, &m.f.owner]).await?;
            let rejected = rejected?;
            anyhow::ensure!(!rejected.repeat && rejected.outcome.is_none(), "stale module accepted: {sql}");
            anyhow::ensure!(m.snapshot().await? == before, "stale module changed resources: {sql}");
            anyhow::ensure!(direct.try_recv().is_err() && notices.try_recv().is_err(), "stale module emitted notification: {sql}");
        }
        m.f.db.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1", &[&m.module, &other_type]).await?;
        let type_result = m.extract(inputs(), &notify).await;
        m.f.db.execute("UPDATE game.items SET type_id=$2 WHERE item_id=$1", &[&m.module, &m.module_type]).await?;
        let type_result = type_result?;
        anyhow::ensure!(!type_result.repeat && type_result.outcome.is_none() && m.snapshot().await? == before, "changed type accepted");
        m.f.db.execute("UPDATE game.items SET singleton=false WHERE item_id=$1", &[&m.f.ship]).await?;
        let hull_result = m.extract(inputs(), &notify).await;
        m.f.db.execute("UPDATE game.items SET singleton=true WHERE item_id=$1", &[&m.f.ship]).await?;
        let hull_result = hull_result?;
        anyhow::ensure!(!hull_result.repeat && hull_result.outcome.is_none() && m.snapshot().await? == before, "invalid hull accepted");
        m.f.db.execute("DELETE FROM game.items WHERE item_id=$1", &[&m.module]).await?;
        let missing = m.extract(inputs(), &notify).await?;
        anyhow::ensure!(!missing.repeat && missing.outcome.is_none() && m.snapshot().await? == before, "missing module accepted");
        anyhow::ensure!(direct.try_recv().is_err() && notices.try_recv().is_err(), "refusal emitted notification");
        Ok(())
    }.await;
    m.cleanup().await;
    result
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn delivered_cycles_checkpoint_counts_not_ledger_slices() -> anyhow::Result<()> {
    let m = MiningFixture::new(10, 1.0).await;
    let result: anyhow::Result<()> = async {
        let fit = m.fit().await?;
        let inputs = || crate::services::effects::parameters::MiningInputs {
            range: fit.dogma.value(Key::Module(m.module), ATTR_MAX_RANGE),
            values: yield_values(&fit.dogma, Key::Module(m.module)),
            destination: destination(&fit, m.ore).map(|capacity| Some((capacity.flag(), capacity))),
        };
        let (notify, _notifications) = tokio::sync::mpsc::unbounded_channel();
        // Two real positive deliveries of one unit, with legal range/room and
        // no timer: call the same cycle terminal used by the running effect.
        for _ in 0..2 {
            let result = m.extract(inputs(), &notify).await?;
            anyhow::ensure!(result.outcome == Some(crate::lua::events::ModuleCycleOutcome::Completed));
        }
        let mut no_yield = inputs();
        no_yield.values[0] = 0.0;
        m.extract(no_yield, &notify).await?;
        m.f.world.flush_positions().await?;
        let events = crate::db::outbox::tests::events(&m.f.db, "MiningCyclesCompleted", m.f.owner).await;
        let total: i64 = events.iter().map(|event| match event {
            crate::lua::events::GameEvent::MiningCyclesCompleted { cycle_count, .. } => *cycle_count,
            _ => 0,
        }).sum();
        anyhow::ensure!(total == 2, "count must follow delivered cycles, excluding zero-yield completion");
        m.f.world.flush_positions().await?;
        anyhow::ensure!(crate::db::outbox::tests::events(&m.f.db, "MiningCyclesCompleted", m.f.owner).await.len() == events.len(),
            "clean checkpoint replayed cycle counts");
        Ok(())
    }.await;
    m.cleanup().await;
    result
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn fixed_rounding_commits_only_positive_yield() -> anyhow::Result<()> {
    let m = MiningFixture::new(10, 1.0).await;
    let result: anyhow::Result<()> = async {
        let before = m.snapshot().await?;
        let mut pending = mining_intent(m.rock, m.ore, m.volume, 0.5);
        let (owner, ship, system) = (m.f.owner, m.f.ship, m.f.system);
        infinity_storage::dao::items::dogma::set_override(&m.f.db, ship, infinity_core::consts::dogma::ATTR_CAPACITY, m.volume * 10.0).await?;
        for (draw, expected) in [(0.75, false), (0.25, true)] {
            pending.draws.normal_round = draw;
            let sde = m.f.sde.clone();
            let (old, old_rx) = tokio::sync::mpsc::unbounded_channel();
            let (delivered, entries) = m.f.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
                let sde = sde.clone();
                let pending = pending.clone();
                Box::pin(async move {
                    let snapshot = crate::services::inventory::hold_storage::HoldCapacity::capture(
                        &Fit::load_unpiloted(tx, sde.clone(), ship).await?, FLAG_CARGO)?;
                    let outcome = deliver(tx, outbox, &sde, owner, system, 1, &pending, snapshot, system).await?;
                    Ok(matches!(outcome, DeliveryOutcome::Delivered(_)))
                })
            }, |delivered, outbox: crate::db::outbox::Outbox| async move {
                Ok::<_, CallError>((delivered, outbox.into_entries()))
            }).await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
            anyhow::ensure!(delivered == expected, "unexpected rounding outcome");
            if expected {
                anyhow::ensure!(m.snapshot().await? == (Some(9), 1, before.2 + 1), "one-unit delivery incorrect");
                let logs = crate::dao::mining_ledger::list(&m.f.db, owner, i64::MIN, i64::MAX).await?;
                anyhow::ensure!((logs[0].type_id, logs[0].quantity, logs[0].quantity_wasted) == (m.ore, 1, 0), "one-unit ledger incorrect");
                use crate::db::outbox::{Effect, Notification};
                anyhow::ensure!(matches!(&entries[..], [Effect::Notification(Notification::Pilot { event: item, .. }), Effect::Notification(Notification::DirectClient { event: ore, .. })] if item == "OnItemChange" && ore == "OnOreMined"), "delivery outbox incorrect");
                drop(old_rx);
                anyhow::ensure!(old.is_closed(), "old cycle receiver stayed open");
                let (fresh, mut fresh_rx) = tokio::sync::mpsc::unbounded_channel();
                m.f.world.register_pilot(owner, fresh);
                for entry in entries {
                    match entry {
                        Effect::Notification(notification) => notification.dispatch_sender(&m.f.world, Some(&old)).map_err(|e| anyhow::anyhow!("dispatch: {e:?}"))?,
                        Effect::Operation(never) => match never {},
                    }
                }
                // The committed item fact follows the live owner route exactly once.
                let (event, _) = fresh_rx.try_recv().map_err(|_| anyhow::anyhow!("new owner missed the committed item fact"))?;
                anyhow::ensure!(event == "OnItemChange" && fresh_rx.try_recv().is_err(),
                    "committed fact was not delivered exactly once, or the new owner received the stale cycle");
            } else {
                anyhow::ensure!(m.snapshot().await? == before && entries.is_empty(), "zero yield changed resources or outbox");
            }
        }
        Ok(())
    }.await;
    m.cleanup().await;
    result
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn critical_yield_uses_locked_quantity_across_rollback() -> anyhow::Result<()> {
    let m = MiningFixture::new(3, 1.0).await;
    let result: anyhow::Result<()> = async {
        let before = m.snapshot().await?;
        let mut pending = mining_intent(m.rock, m.ore, m.volume, 10.0);
        pending.inputs.crit_probability = 1.0;
        pending.inputs.crit_quantity_multiplier = 0.5;
        pending.draws.crit_round = 0.25;
        let calculated = rounding::mining_result(pending.inputs, pending.unit_volume, 3, pending.draws).unwrap();
        anyhow::ensure!((calculated.normal_quantity, calculated.critical_hit_quantity) == (3, 2), "critical yield did not use locked quantity");
        let (notify, mut direct) = tokio::sync::mpsc::unbounded_channel();
        let (pilot, mut notices) = tokio::sync::mpsc::unbounded_channel();
        m.f.world.register_pilot(m.f.owner, pilot);
        let (owner, ship, system) = (m.f.owner, m.f.ship, m.f.system);
        infinity_storage::dao::items::dogma::set_override(&m.f.db, ship, infinity_core::consts::dogma::ATTR_CAPACITY, m.volume * 10.0).await?;
        for rollback in [true, false] {
            let sde = m.f.sde.clone();
            let world = m.f.world.clone();
            let cycle = notify.clone();
            let outcome: Result<(), CallError> = m.f.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
                let sde = sde.clone();
                let pending = pending.clone();
                Box::pin(async move {
                    let snapshot = crate::services::inventory::hold_storage::HoldCapacity::capture(
                        &Fit::load_unpiloted(tx, sde.clone(), ship).await?, FLAG_CARGO)?;
                    assert!(matches!(deliver(tx, outbox, &sde, owner, system, 1, &pending, snapshot, system).await?, DeliveryOutcome::Delivered(_)));
                    if rollback { return Err(CallError::Internal(anyhow::anyhow!("injected rollback"))); }
                    Ok(())
                })
            }, |(), outbox| async move {
                crate::db::outbox::dispatch_sender((), outbox, &world, Some(&cycle))
            }).await;
            if rollback {
                anyhow::ensure!(outcome.is_err() && m.snapshot().await? == before && notices.try_recv().is_err() && direct.try_recv().is_err(), "rollback changed resources or sent notices");
            } else {
                outcome.map_err(|e| anyhow::anyhow!("{e:?}"))?;
                anyhow::ensure!(m.snapshot().await? == (None, 3, before.2 + 1), "committed delivery incorrect");
                let (first, _) = notices.try_recv()?;
                let (event, args) = direct.try_recv()?;
                anyhow::ensure!(first == "OnItemChange" && event == "OnOreMined" && notices.try_recv().is_err() && direct.try_recv().is_err(), "delivery notices incorrect");
                let Some(Value::Dict(fields)) = args.first() else { anyhow::bail!("missing ore notice fields") };
                anyhow::ensure!(fields.iter().any(|(key, value)| *key == Value::str("amountCritBonus") && *value == Value::Int(2)), "critical notice incorrect");
            }
        }
        Ok(())
    }.await;
    m.cleanup().await;
    result
}

async fn wait_for_blocked(client: &tokio_postgres::Client, blocker: i32) -> anyhow::Result<()> {
    tokio::time::timeout(WAIT, async {
        loop {
            let blocked: bool = client.query_one("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))) AS blocked", &[&blocker]).await?.get("blocked");
            if blocked { return Ok::<(), tokio_postgres::Error>(()); }
            tokio::task::yield_now().await;
        }
    }).await.map_err(|_| anyhow::anyhow!("extraction did not block on the ship row"))??;
    Ok(())
}

async fn blocked_extraction(m: &MiningFixture, cancel: bool) -> anyhow::Result<()> {
    let fit = m.fit().await?;
    let (notify, mut direct) = tokio::sync::mpsc::unbounded_channel();
    let (pilot, mut notices) = tokio::sync::mpsc::unbounded_channel();
    m.f.world.register_pilot(m.f.owner, pilot);
    let before = m.snapshot().await?;
    let config = crate::tests::database::test_database().to_pg_config()?;
    let (observer, observer_connection) = config.connect(tokio_postgres::NoTls).await?;
    let observer_task = tokio::spawn(async move { observer_connection.await });
    let (mut client, connection) = config.connect(tokio_postgres::NoTls).await?;
    let connection_task = tokio::spawn(async move { connection.await });
    let blocker: i32 = client.query_one("SELECT pg_backend_pid() AS pid", &[]).await?.get("pid");
    let tx = client.transaction().await?;
    tx.query_one("SELECT item_id FROM game.items WHERE item_id=$1 FOR UPDATE", &[&m.f.ship]).await?;
    let db = m.f.db.clone();
    let world = m.f.world.clone();
    let (owner, ship, system, module, module_type, rock) = (m.f.owner, m.f.ship, m.f.system, m.module, m.module_type, m.rock);
    let inputs = crate::services::effects::parameters::MiningInputs {
        range: fit.dogma.value(Key::Module(module), ATTR_MAX_RANGE),
        values: yield_values(&fit.dogma, Key::Module(module)),
        destination: destination(&fit, m.ore).map(|capacity| Some((capacity.flag(), capacity))),
    };
    let mut handle = tokio::spawn(async move {
        let result = extract(&db, &world, &notify, owner, ship, system, inputs, module, module_type, FLAG_HI_SLOT_FIRST, rock).await;
        result
    });
    let barrier = wait_for_blocked(&observer, blocker).await;
    let update = if barrier.is_ok() && !cancel {
        tx.execute("UPDATE game.items SET online=false WHERE item_id=$1", &[&m.module]).await.map(|_| ())
    } else { Ok(()) };
    if cancel { handle.abort(); }
    let commit = tx.commit().await;
    let completion = if cancel {
        let _ = handle.await;
        let result = tokio::time::timeout(WAIT, infinity_economy::market::lock()).await
            .map(|guard| drop(guard)).map_err(|_| anyhow::anyhow!("owned extraction did not finish"));
        result
    } else {
        match tokio::time::timeout(WAIT, &mut handle).await {
            Ok(joined) => joined.map_err(|e| anyhow::anyhow!("extraction task: {e}"))
                .and_then(|r| r.map_err(|e| anyhow::anyhow!("extract: {e:?}")))
                .and_then(|result| if result.repeat || result.outcome.is_some() { Err(anyhow::anyhow!("stale extraction repeated or classified")) } else { Ok(()) }),
            Err(_) => {
                handle.abort();
                let _ = handle.await;
                let _ = tokio::time::timeout(WAIT, infinity_economy::market::lock()).await;
                Err(anyhow::anyhow!("extraction did not finish"))
            }
        }
    };
    drop(observer);
    let _ = observer_task.await;
    drop(client);
    let _ = connection_task.await;
    barrier?;
    update?;
    commit?;
    completion?;
    if cancel {
        anyhow::ensure!(m.snapshot().await? == (None, 1, before.2 + 1), "cancelled caller did not deliver exactly once");
        let logs = crate::dao::mining_ledger::list(&m.f.db, m.f.owner, i64::MIN, i64::MAX).await?;
        anyhow::ensure!((logs[0].type_id, logs[0].solar_system_id, logs[0].quantity, logs[0].quantity_wasted) == (m.ore, m.f.system, 1, 0), "cancelled delivery ledger incorrect");
        let rock = m.rock;
        anyhow::ensure!(m.f.world.with(m.f.system, move |s| s.rock_field(rock)).await.flatten().is_none(), "depleted rock remains cached");
        anyhow::ensure!(m.f.world.ball(m.f.system, m.rock).await.is_none(), "depleted rock remains in actor");
        anyhow::ensure!(notices.try_recv().map(|n| n.0).ok().as_deref() == Some("OnItemChange") && direct.try_recv().map(|n| n.0).ok().as_deref() == Some("OnOreMined") && notices.try_recv().is_err() && direct.try_recv().is_err(), "cancelled delivery notices incorrect");
    } else {
        anyhow::ensure!(m.snapshot().await? == before, "stale raced extraction changed resources");
        anyhow::ensure!(direct.try_recv().is_err() && notices.try_recv().is_err(), "stale raced extraction emitted notices");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn module_changed_while_ship_locked_refuses_original_intent() -> anyhow::Result<()> {
    let m = MiningFixture::new(10, 1.0).await;
    let result = blocked_extraction(&m, false).await;
    m.cleanup().await;
    result
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn cancelled_caller_still_completes_last_unit_depletion() -> anyhow::Result<()> {
    let m = MiningFixture::new(1, 1.0).await;
    let result = blocked_extraction(&m, true).await;
    m.cleanup().await;
    result
}

#[cfg(feature = "tests-combat")]
mod sql_counts;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE"]
async fn depleted_field_lock_keeps_ore_and_ledger_uncommitted() -> anyhow::Result<()> {
    let m = MiningFixture::new(1, 1.0).await;
    let result = async {
        let fit = m.fit().await?;
        let inputs = crate::services::effects::parameters::MiningInputs {
            range: 10000.0, values: yield_values(&fit.dogma, Key::Module(m.module)),
            destination: destination(&fit, m.ore).map(|capacity| Some((capacity.flag(), capacity))),
        };
        let config = crate::tests::database::test_database().to_pg_config()?;
        let (mut client, connection) = config.connect(tokio_postgres::NoTls).await?;
        let connection_task = tokio::spawn(async move { connection.await });
        let (observer, connection) = config.connect(tokio_postgres::NoTls).await?;
        let observer_task = tokio::spawn(async move { connection.await });
        let blocker: i32 = client.query_one("SELECT pg_backend_pid() AS pid", &[]).await?.get("pid");
        let tx = client.transaction().await?;
        tx.query_one("SELECT field_id FROM game.asteroid_fields WHERE field_id=$1 FOR UPDATE", &[&m.f.system]).await?;
        let db = m.f.db.clone(); let world = m.f.world.clone();
        let (owner, ship, system, module, module_type, rock) = (m.f.owner, m.f.ship, m.f.system, m.module, m.module_type, m.rock);
        let (notify, _rx) = tokio::sync::mpsc::unbounded_channel();
        let handle = tokio::spawn(async move {
            extract(&db, &world, &notify, owner, ship, system, inputs, module, module_type, FLAG_HI_SLOT_FIRST, rock).await
        });
        let blocked = wait_for_blocked(&observer, blocker).await;
        // Plain MVCC reads do not wait for the extraction's row locks. Before
        // consolidation the ore and ledger were already visible at this barrier.
        let visible = async {
            let rock = observer.query_one("SELECT quantity FROM game.asteroids WHERE asteroid_id=$1", &[&rock]).await?.get::<_, i64>("quantity");
            let cargo = observer.query_one("SELECT COALESCE(sum(quantity),0)::bigint AS n FROM game.items WHERE location_id=$1 AND owner_id=$2 AND type_id=$3 AND flag_id=$4", &[&ship, &owner, &m.ore, &FLAG_CARGO]).await?.get::<_, i64>("n");
            let logs = observer.query_one("SELECT count(*) AS n FROM game.character_mining_ledger WHERE character_id=$1 AND solar_system_id=$2", &[&owner, &system]).await?.get::<_, i64>("n");
            Ok::<_, anyhow::Error>((rock, cargo, logs))
        }.await;
        tx.commit().await?;
        let completion = tokio::time::timeout(WAIT, handle).await??;
        drop(client); drop(observer);
        connection_task.await??; observer_task.await??;
        blocked?;
        anyhow::ensure!(visible? == (1, 0, 0), "depletion escaped the primary transaction");
        let completion = completion.map_err(|e| anyhow::anyhow!("extract: {e:?}"))?;
        anyhow::ensure!(!completion.repeat && completion.error.is_none(), "depletion failed");
        anyhow::ensure!(m.snapshot().await? == (None, 1, 1), "committed depletion lost conservation");
        let marker = infinity_storage::dao::asteroids::field(&m.f.db, system).await?.unwrap();
        anyhow::ensure!(marker.depleted_at.is_some(), "field deadline marker not committed");
        Ok(())
    }.await;
    m.cleanup().await;
    result
}
