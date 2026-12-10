//! Fresh prepared installation and whole-wave sleep authority share one cold boundary.
use super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn prepared_survivor_and_sleeping_wave_keep_original_identity() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let world = World::new(db.clone(), sde, 1);
    let member = infinity_storage::dao::dungeon_instances::Member {
        npc_id: 9_500_000_000_001, site_id: 9_500_000_000_000,
        wave_key: "retained-wave".into(), type_id: 56189,
        pos: [1000.0, 2000.0, 3000.0], health: [0.4, 0.3, 0.2], dead: false,
    };
    let law = crate::services::crimewatch::law::LawCold::acquire(&world).await;
    let prepared = crate::services::combat::npc::prepare_cold(&db, &world,
        Arc::downgrade(&world), &law, 1, 1_000_127, &member).await.unwrap();
    assert!(world.with(1, |_| ()).await.is_none(), "preparation never loads or publishes an actor");
    let mut actor = crate::space::System::new(1, Arc::new(crate::space::Pilots::default()), infinity_core::time::now_ms());
    prepared.install(&mut actor).unwrap();
    let ball = actor.ball(member.npc_id).unwrap();
    assert_eq!((ball.id, ball.type_id, ball.pos), (member.npc_id, member.type_id, member.pos));
    assert!(actor.is_npc(member.npc_id));
    let membership = actor.combat_membership_generation(member.npc_id).unwrap();
    assert!(actor.has_current_law(member.npc_id, membership));
    let snapshot = actor.combat_condition_snapshot(member.npc_id).unwrap();
    let condition = snapshot.single().unwrap();
    for layer in 0..3 {
        assert!((condition.now[layer] / condition.stats.max[layer] - member.health[layer]).abs() < 1e-12);
    }
    let sleeping = [SleepingWave { site_id: 10, members: vec![(101, 201), (102, 202)] }];
    assert!(sleeping_owns(10, &[(102, 202), (101, 201)], &sleeping).unwrap());
    assert!(!sleeping_owns(11, &[(103, 203)], &sleeping).unwrap());
    assert!(sleeping_owns(10, &[(101, 201)], &sleeping).is_err(), "partial sleep must not be consumed or rebuilt");
    assert!(sleeping_owns(10, &[(101, 999), (102, 202)], &sleeping).is_err());
    assert!(sleeping_owns(11, &[(101, 201), (102, 202)], &sleeping).is_err());
    assert_eq!(sleeping[0].members, [(101, 201), (102, 202)]);
}
