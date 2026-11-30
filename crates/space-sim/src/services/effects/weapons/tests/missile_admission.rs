use super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn registered_zero_missile_commits_before_terminal() {
    use crate::services::drones::tests::fixture::Fixture;
    crate::tests::init_config();
    let mut fixture = Fixture::real_system().await;
    let (victim, victim_ship) = fixture.add_pilot().await;
    let result = crate::tests::catch_scenario(async {
        let charge = missile_charge(&fixture.sde);
        let effect = fixture.sde.types.iter().filter(|ty| ty.published == Some(true))
            .find_map(|ty| ty.effects().iter().filter_map(|row| crate::services::effects::registry::resolve(&fixture.sde, row.effect_id)).find(|effect| effect.kind == crate::services::effects::EffectKind::Missile).map(|effect| effect.id))
            .expect("published missile effect");
        let ship_type = fixture.world.ball(fixture.system, fixture.ship).await.expect("source ship").type_id;
        crate::services::tests::fixture::bind_cold(&fixture.world, fixture.system, ship_type, &[(fixture.owner, fixture.ship), (victim, victim_ship)]).await;
        crate::services::crimewatch::control::set_safety(&fixture.db, &fixture.world, fixture.owner, crate::services::crimewatch::control::SafetyLevel::None).await.unwrap();
        let illegal = crate::services::crimewatch::classify(&fixture.db, &fixture.world, fixture.system, fixture.owner, victim).await.unwrap();
        fixture.world.with(fixture.system, |s| crate::space::snapshot::facts_test_init(s, 8, 4)).await.unwrap();
        let system = fixture.system;
        let victim_ship_id = victim_ship;
        fixture.world.with(system, move |s| s.command(victim_ship_id, |ball, _, _| {
            ball.pos = [1_000_000.0, 0.0, 0.0];
            ball.old_pos = ball.pos;
            ball.vel = [0.0; 3];
            ball.old_vel = ball.vel;
            vec![]
        })).await.unwrap();
        assert!(fixture.world.after(system, 1_000).await);
        let condition_before = crate::services::combat::tests::remote_repair_db::condition(&fixture.world, system, victim_ship).await.now;
        let owned = attempt(&fixture.world, system, fixture.ship, None, Some(effect), charge).await;
        let saved = owned.facts();
        let from = fixture.world.ball(system, fixture.ship).await.unwrap();
        let target = fixture.world.ball(system, victim_ship).await.unwrap();
        let target_pos = target.pos;
        let ship_type_id = ship_type;
        let missile = Missile { charge, raw: [0.0; 4], aoe_cloud: 1.0, aoe_velocity: 1.0, drf: 1.0, velocity: 1.0, flight_time_ms: 60_000.0, weapon: charge, illegal, dot: None };
        let owner = fixture.owner;
        let source_ship = fixture.ship;
        let receipt = crate::services::effects::tests::fixture::fenced(owner, async {
            launch_missile(fixture.db.clone(), fixture.world.clone(), system, from, target, owner, None, missile, None, owned).await.unwrap();
            assert!(fixture.world.with(system, |_| ()).await.is_some());
            let found = fixture.world.with(system, move |s| s.retained_crimes_for_owner(owner)).await.unwrap();
            assert_eq!(found.len(), 1);
            let receipt = found.into_iter().next().unwrap();
            assert!(receipt.disposition().is_none());
            let source = receipt.source();
            assert_eq!((source.activation, source.sequence), (saved.activation, saved.sequence));
            assert_eq!((source.entity.item_id, source.entity.type_id, source.entity.character_id, source.actual_actor_character, source.module_id, source.effect_id, source.weapon_type_id), (fixture.ship, ship_type_id, Some(fixture.owner), Some(fixture.owner), None, Some(effect), Some(charge)));
            let crate::lua::events::GameEvent::CrimeAccepted { char_id, aggressor, source, target, module_id, effect_id, target_owner, .. } = receipt.event() else { panic!("retained event") };
            assert_eq!((*char_id, *aggressor, source.item_id, source.incarnation, target.item_id, *module_id, *effect_id), (fixture.owner, fixture.owner, fixture.ship, saved.entity.incarnation, victim_ship, None, Some(effect)));
            assert!(matches!(target_owner, crate::lua::events::combat::AcceptedOwner::Character { character, .. } if *character == victim));
            assert!(crate::dao::progress::source(&fixture.db, "business", receipt.key()).await.unwrap().is_none());
            let projectile = fixture.world.with(system, move |s| {
                let mut found = None;
                for ball in s.balls() {
                    let ship = ball.slim.iter().find(|(name, _)| *name == "sourceShipID").and_then(|(_, value)| value.as_int());
                    if ball.owner_id == owner && ball.type_id == charge && ship == Some(source_ship) {
                        assert!(found.is_none(), "one registered projectile");
                        found = Some((ball.id, ball.pos));
                    }
                }
                found
            }).await.unwrap().expect("registered projectile");
            assert!(crate::space::dist(projectile.1, target_pos) > fixture.sde.types.get(charge).and_then(|ty| ty.radius).unwrap_or(1.0) + fixture.sde.types.get(ship_type_id).and_then(|ty| ty.radius).unwrap_or(1.0));
            assert_eq!(crate::services::combat::tests::remote_repair_db::condition(&fixture.world, system, victim_ship).await.now, condition_before);
            (receipt, projectile.0)
        }).await;
        let (receipt, projectile) = receipt;
        let key = receipt.key().to_owned();
        let event = receipt.event().clone();
        assert!(fixture.world.ball(system, projectile).await.is_some());
        assert_eq!(crate::services::combat::tests::remote_repair_db::condition(&fixture.world, system, victim_ship).await.now, condition_before);
        let stored = crate::services::effects::tests::fixture::committed_row(&fixture.db, receipt).await;
        assert_eq!((stored.source_key.as_str(), &stored.event), (key.as_str(), &event));
        assert_eq!(fixture.db.query_one("SELECT count(*)::bigint AS n FROM game.progress_events WHERE kind = 'CrimeAccepted' AND subject_character_id = $1", &[&fixture.owner]).await.unwrap().get::<_, i64>("n"), 1);
        assert!(fixture.world.ball(system, projectile).await.is_some());
        assert_eq!(crate::services::combat::tests::remote_repair_db::condition(&fixture.world, system, victim_ship).await.now, condition_before);
        fixture.world.remove_ball(system, projectile).await;
        assert!(fixture.world.after(system, 1_000).await);
        assert!(fixture.world.ball(system, projectile).await.is_none());
        let retained = crate::dao::progress::source(&fixture.db, "business", &key).await.unwrap().expect("same canonical row");
        assert_eq!((retained.source_key.as_str(), &retained.event), (key.as_str(), &event));
        assert_eq!(fixture.db.query_one("SELECT count(*)::bigint AS n FROM game.progress_events WHERE kind = 'CrimeAccepted' AND subject_character_id = $1", &[&fixture.owner]).await.unwrap().get::<_, i64>("n"), 1);
        assert_eq!(crate::services::combat::tests::remote_repair_db::condition(&fixture.world, system, victim_ship).await.now, condition_before);
    }).await;
    crate::services::crimewatch::control::clear(&fixture.db, &fixture.world, fixture.owner).await.unwrap();
    crate::services::crimewatch::control::clear(&fixture.db, &fixture.world, victim).await.unwrap();
    fixture.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
