use super::*;
use super::super as panic;

#[derive(Clone, Copy)]
enum Case { Hulls, Dock, DockCommit, CloakWarp, Flat, FrozenMissile }

async fn run(case: Case) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let effect = infinity_core::consts::dogma::EFFECT_INDUSTRIAL_INVULNERABILITY;
    let duration = sde.dogma.effect(effect).and_then(|row| row.duration_attribute_id).expect("duration");
    let attrs = [(duration, 1_500.0), (infinity_core::consts::dogma::ATTR_BUFF_DURATION, 60_000.0),
        (infinity_core::consts::dogma::ATTR_REACTIVATION_DELAY, 3_000.0)];
    let mut scene = panic::fixture::Scene::open();
    let result = crate::tests::catch_scenario(async {
        let system = sde.map.systems().filter(|system| system.security.is_some_and(|security| security.is_finite() && security <= 0.0)
            && system.constellation_id.is_some_and(|id| sde.map.constellation(id).is_some())
            && system.region_id.is_some_and(|id| sde.map.region(id).is_some())
            && sde.map.celestials(system.solar_system_id).next().is_some()
            && sde.map.celestials(system.solar_system_id).all(|body| [body.x, body.y, body.z].into_iter().all(|v| v.is_some_and(f64::is_finite)))
            && sde.map.stations().find(|station| station.solar_system_id == Some(system.solar_system_id)
                && station.constellation_id.is_some() && station.region_id.is_some()
                && sde.map.celestial(station.station_id).is_some_and(|body| body.x.is_some() && body.y.is_some() && body.z.is_some()))
                .is_some_and(|station| station.constellation_id == system.constellation_id && station.region_id == system.region_id
                    && station.owner_id.is_some()
                    && station.type_id.and_then(|id| i32::try_from(id).ok()).is_some_and(|id| sde.types.get(id).is_some())
                    && sde.map.celestial(station.station_id).is_some_and(|body| body.solar_system_id == Some(system.solar_system_id)
                        && body.type_id.and_then(|id| i32::try_from(id).ok()).is_some_and(|id| sde.types.get(id).is_some())
                        && [body.x, body.y, body.z].into_iter().all(|v| v.is_some_and(f64::is_finite)))))
            .map(|system| system.solar_system_id).min().expect("no lawful SDE system with a usable station and celestial coordinates");
        let first = panic::in_space(&db, &sde, panic::MODULE_TYPE, effect, &attrs, &[], Some(system), None).await;
        scene.adopt(first);
        scene.start(&db, &sde).await;
        match case {
            Case::Hulls => {
                for (index, hull) in [650, 37135, 91901].into_iter().enumerate() {
                    let source = if index == 0 { 0 } else { panic::adopt_source(&mut scene, &db, &sde, effect, &attrs).await };
                    let drone = ordinary_drone(&sde, hull).expect("ordinary turret drone fitting receiver bay and bandwidth");
                    consumer_hull(&mut scene, source, &db, &sde, hull, drone).await;
                }
            }
            Case::Dock => docking::dock_consumer(&mut scene, &db, &sde, effect, &attrs).await,
            Case::DockCommit => docking::dock_commit_consumer(&mut scene, &db, &sde, effect, &attrs).await,
            Case::CloakWarp => actions::cloak_and_warp_consumer(&mut scene, &db, &sde, effect, &attrs).await,
            Case::Flat => flat::flat_consumer(&mut scene, &db, &sde, effect, &attrs).await,
            Case::FrozenMissile => missiles::frozen_consumer(&mut scene, &db, &sde).await,
        }
    }).await;
    scene.close(&db, result).await;
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_hulls() { run(Case::Hulls).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_dock() { run(Case::Dock).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_dock_commit() { run(Case::DockCommit).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_cloak_warp() { run(Case::CloakWarp).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_flat() { run(Case::Flat).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially, one Lua host per process"]
async fn panic_frozen_missile() { run(Case::FrozenMissile).await; }
