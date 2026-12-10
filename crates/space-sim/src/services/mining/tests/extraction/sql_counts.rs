//! Isolated real-consumer statement windows. Copy this file and its module
//! declaration unchanged to a baseline: only the public-in-crate extract/contact
//! entry points are exercised, never the delivery implementation contract.
//! Run each exact test in its own process. Fixture Worlds do not start the
//! periodic snapshot driver; contact scheduling is held at its real callback
//! until the measurement window opens, while mining phases use the real worker.
use super::*;
use std::{future::Future, io, sync::{Arc, Mutex}, time::Duration};
use infinity_core::consts::{CATEGORY_DRONE, dogma::*};
use crate::services::effects::{registry, registry::EffectAttribute, EffectKind};
use crate::space::drone::{DroneAction, DroneEffects, DroneOrder};

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

async fn rollover(db: &Db) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    db.execute("SELECT 1", &[]).await.unwrap();
}

async fn measure<T>(db: &Db, label: &str, operation: impl Future<Output = T>) -> T {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let capture = Capture(bytes.clone());
    // A process-wide subscriber also captures extract/contact's owned tokio tasks.
    // A scoped future subscriber does not propagate through tokio::spawn.
    tracing::subscriber::set_global_default(tracing_subscriber::fmt()
        .without_time().with_ansi(false).with_writer(move || capture.clone()).finish()).unwrap();
    infinity_storage::timing::startup_complete();
    rollover(db).await;
    bytes.lock().unwrap().clear();
    let result = operation.await;
    rollover(db).await;
    let output = String::from_utf8(bytes.lock().unwrap().clone()).unwrap();
    let summaries = output.lines().filter(|line| line.contains("database timing summary")).collect::<Vec<_>>();
    assert_eq!(summaries.len(), 1, "measurement crossed a timing window: {output}");
    let summary = summaries[0];
    let count = |kind: &str| -> u64 {
        summary.split_once(&format!("{kind}={{count=")).unwrap().1.split(',').next().unwrap().parse().unwrap()
    };
    assert!(!summary.contains("top_complete=false"), "timing sites overflowed: {output}");
    // The opening sentinel belongs to this window; the closing one starts the next.
    // No fixture or readback SQL runs between these boundaries. Top sites are a
    // duration-ranked sample (five per kind), not an exhaustive statement trace.
    println!("{label}: statements={} checkouts={} transactions={} commits={}\n{summary}",
        count("statement") - 1, count("checkout") - 1, count("transaction"), count("commit"));
    assert_eq!(count("transaction"), count("commit"), "unexpected failed/retried transaction: {output}");
    assert!((1..=2).contains(&count("transaction")), "unexpected background transaction: {output}");
    result
}

async fn laser(quantity: i64) -> anyhow::Result<()> {
    let m = MiningFixture::new(quantity, 1.0).await;
    let result = async {
        let fit = m.fit().await?;
        let inputs = crate::services::effects::parameters::MiningInputs {
            range: 10000.0, values: yield_values(&fit.dogma, Key::Module(m.module)),
            destination: destination(&fit, m.ore).map(|capacity| Some((capacity.flag(), capacity))),
        };
        let (notify, _rx) = tokio::sync::mpsc::unbounded_channel();
        let result = measure(&m.f.db, if quantity == 1 { "laser depleted" } else { "laser ordinary" }, m.extract(inputs, &notify)).await?;
        anyhow::ensure!(result.error.is_none() && result.repeat == (quantity > 1), "laser failed");
        let (remaining, held, _) = m.snapshot().await?;
        anyhow::ensure!(held == 1 && remaining == if quantity == 1 { None } else { Some(quantity - 1) }, "laser conservation failed");
        Ok(())
    }.await;
    m.cleanup().await;
    result
}

async fn drone(quantity: i64) -> anyhow::Result<()> {
    let m = MiningFixture::new(quantity, 1.0).await;
    let result = async {
        let f = &m.f;
        let (ty, duration) = f.sde.types.iter().filter(|t| t.published == Some(true) && t.category_id == Some(CATEGORY_DRONE))
            .find_map(|t| t.effects().iter().filter_map(|e| registry::resolve(&f.sde, e.effect_id))
                .find(|e| e.kind == EffectKind::Mining)
                .map(|e| (t.type_id, e.attribute(EffectAttribute::Duration).unwrap_or(ATTR_RATE_OF_FIRE)))).unwrap();
        crate::services::drones::tests::fixture::train_drone(&f.db, &f.sde, &f.world, f.owner, ty).await;
        let id = infinity_storage::dao::items::creation::positioned(&f.db, ty, f.owner, f.system, [0.0; 3]).await?;
        for (attribute, value) in [(ATTR_MINING_AMOUNT, m.volume), (ATTR_WASTE_PROBABILITY, 0.0),
            (ATTR_CRIT_CHANCE, 0.0), (duration, 1000.0), (ATTR_MAX_RANGE, 10000.0),
            (ATTR_MAX_TARGET_RANGE, 10000.0), (ATTR_SCAN_RESOLUTION, 1_000_000.0)] {
            f.set(id, attribute, value).await;
        }
        let entries = crate::services::drones::inventory::restore_specs(&f.db, f.sde.clone(), f.system).await
            .map_err(|e| anyhow::anyhow!("restore: {e:?}"))?;
        let bandwidth = entries.iter().find(|e| e.ball.id == id).unwrap().spec.bandwidth;
        let owner = f.owner; let ship = f.ship; let rock = m.rock;
        let token = f.world.with(f.system, move |s| s.reserve_drone_launch(owner, ship, &[bandwidth], 1_000_000.0, 1_000_000.0)).await.unwrap().unwrap();
        let real = crate::services::drones::worker::effects(f.db.clone(), Arc::downgrade(&f.world), f.system);
        let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
        let effects: DroneEffects = Arc::new(move |s, action| {
            match action {
                DroneAction::Contact { drone, return_to_bay, .. } => {
                    assert!(!return_to_bay);
                    let _ = send.send(drone);
                    None
                }
                action => real(s, action),
            }
        });
        let ack = f.world.with(f.system, move |s| s.complete_drone_launch(token, owner, ship, entries, effects)).await.unwrap().unwrap();
        ack.await.unwrap();
        assert!(f.world.with(f.system, move |s| s.drone_order(id, owner, ship, DroneOrder::Mine(rock))).await.unwrap());
        let contact = tokio::time::timeout(Duration::from_secs(30), receive.recv()).await?.unwrap();
        let intent = contact.pending().unwrap();
        let expected = rounding::mining_result(intent.inputs, intent.unit_volume, quantity, intent.draws).unwrap();
        let taken = expected.normal_quantity;
        anyhow::ensure!(taken > 0 && expected.wasted_quantity == 0 && expected.critical_hit_quantity == 0, "unexpected drone yield");
        measure(&f.db, if quantity == 1 { "drone contact depleted" } else { "drone contact ordinary" },
            crate::services::drones::inventory::returning::contact(&f.db, &f.world, f.system, contact, false)).await
            .map_err(|e| anyhow::anyhow!("contact: {e:?}"))?;
        let (remaining, held, _) = m.snapshot().await?;
        anyhow::ensure!(held == taken && remaining == if quantity == taken { None } else { Some(quantity - taken) }, "drone conservation failed");
        let logs = crate::dao::mining_ledger::list(&f.db, owner, i64::MIN, i64::MAX).await?;
        anyhow::ensure!(logs.len() == 1 && logs[0].quantity == taken && logs[0].quantity_wasted == 0, "drone ledger conservation failed");
        Ok(())
    }.await;
    m.cleanup().await;
    result
}

#[tokio::test]
#[ignore = "dedicated database with real SDE; run this exact test alone in its process with --nocapture"]
async fn laser_ordinary_sql_counts() -> anyhow::Result<()> { laser(10).await }
#[tokio::test]
#[ignore = "dedicated database with real SDE; run this exact test alone in its process with --nocapture"]
async fn laser_depleted_sql_counts() -> anyhow::Result<()> { laser(1).await }
#[tokio::test]
#[ignore = "dedicated database with real SDE; run this exact test alone in its process with --nocapture"]
async fn drone_contact_ordinary_sql_counts() -> anyhow::Result<()> { drone(10).await }
#[tokio::test]
#[ignore = "dedicated database with real SDE; run this exact test alone in its process with --nocapture"]
async fn drone_contact_depleted_sql_counts() -> anyhow::Result<()> { drone(1).await }
