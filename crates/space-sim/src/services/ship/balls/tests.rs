use crate::services::fit::Fit;
use super::*;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_FITTING_FIRST, dogma::{ATTR_ARMOR_HP, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE, ATTR_SHIELD_CHARGE}};
use crate::db::Db;
use infinity_storage::dao::{items::{creation, dogma}, skills::training};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn unpiloted_ball_excludes_owner_skills_and_restores_fitted_condition() {
    crate::tests::init_config();
    let db = Db::connect(&infinity_config::deployment::DatabaseConfig { schema_on_start: false, ..crate::tests::database::test_database() }).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let hull = sde.types.iter().find(|t| t.category_id == Some(CATEGORY_SHIP) && t.attribute(ATTR_ARMOR_HP).unwrap_or(0.0) > 100.0).unwrap().type_id;
    let plate = sde.types.iter().find(|t| t.name.as_deref() == Some("400mm Steel Plates I")).expect("armor plate in SDE").type_id;
    let skill = sde.types.iter().find(|t| t.name.as_deref() == Some("Hull Upgrades")).expect("Hull Upgrades in SDE").type_id;
    let station = sde.map.stations().next().unwrap().station_id;
    let (account, owner, ship) = db.transaction(
        |tx, _: &mut ()| Box::pin(async move {
            let account: i64 = tx.query_one("INSERT INTO game.accounts (user_name, password_hash, role) VALUES (nextval('game.accounts_user_id_seq')::text, ''::bytea, 0) RETURNING user_id", &[]).await?.get("user_id");
            let owner: i64 = tx.query_one("INSERT INTO game.characters (user_id, name, race_id, bloodline_id, gender_id, corporation_id, station_id, balance) VALUES ($1, nextval('game.characters_character_id_seq')::text, 1, 1, 1, 1, $2, 0) RETURNING character_id", &[&account, &station]).await?.get("character_id");
            let ship = creation::positioned(tx, hull, owner, station, [1.0, 2.0, 3.0]).await?;
            infinity_storage::dao::items::ship_assembly::begin_new(tx, &[ship]).await?;
            Ok::<_, infinity_storage::Error>((account, owner, ship))
        }),
        |value, ()| async move { Ok(value) },
    ).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
    let db = test_db;
    let assembly = infinity_storage::dao::items::ship_appearance::load(&db, ship).await.unwrap().unwrap().assembly.expect("positive persisted assembly");
    training::starting_skill(&db, owner, skill, 5, 256000).await.unwrap();
    let bare = Fit::load_unpiloted(&db, sde.clone(), ship).await.ok().unwrap().dogma.value(Key::Ship, ATTR_ARMOR_HP);
    creation::fitted_items(&db, ship, owner, &[(plate, FLAG_FITTING_FIRST, 1)]).await.unwrap();
    let fit = Fit::load_unpiloted(&db, sde.clone(), ship).await.ok().unwrap();
    let armor = fit.dogma.value(Key::Ship, ATTR_ARMOR_HP);
    assert!(armor > bare, "fitted plate must increase armor");
    assert!(fit.dogma.source_type(Key::Char).is_none());
    assert!(fit.dogma.source_type(Key::Skill(skill)).is_none());
    let piloted = Fit::load(&db, sde.clone(), owner, ship).await.ok().unwrap();
    assert!(piloted.dogma.value(Key::Ship, ATTR_ARMOR_HP) > armor, "owner skill must affect only piloted fit");
    let ids = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE];
    assert_eq!(dogma::save_conditions(&db, station, &ids, &[(ship, [0.0, armor / 2.0, 0.0], 0)]).await.unwrap(), vec![ship]);
    let row = FreeShip { item_id: ship, type_id: hull, owner_id: owner, corporation_id: 1, alliance_id: 0, pos: [1.0, 2.0, 3.0] };
    let loser = combat::prepare_condition_with_fit(&db, ship, &fit.dogma).await.ok().unwrap();
    assert!((loser.fractions()[1] - 0.5).abs() < 1e-9);
    assert_eq!(dogma::save_conditions(&db, station, &ids, &[(ship, [0.0, armor / 4.0, 0.0], 0)]).await.unwrap(), vec![ship]);
    let prepared_pilot = super::piloted(&db, sde.clone(), &row, owner, 0.5).await.ok().unwrap();
    assert_eq!(prepared_pilot.assembly, Some(assembly));
    assert_eq!(prepared_pilot.ball.char_id, Some(owner));
    assert!(prepared_pilot.ball.interactive);
    assert!((prepared_pilot.ball.health[1] - (1.0 - armor / 4.0 / piloted.dogma.value(Key::Ship, ATTR_ARMOR_HP))).abs() < 1e-9);
    let prepared = unpiloted(&db, sde.clone(), &row).await.ok().unwrap();
    assert_eq!(prepared.assembly, Some(assembly));
    assert!((prepared.ball.health[1] - 0.75).abs() < 1e-9);
    let mut system = crate::space::System::default();
    assert!(system.ship_condition(ship).is_none());
    prepared.install(&mut system, |system, ball| system.insert(ball));
    assert_eq!(system.ship_assembly(ship), Some(assembly));
    assert!((system.ship_condition(ship).unwrap().1 - armor / 4.0).abs() < 1e-9);
    assert_eq!(dogma::save_conditions(&db, station, &ids, &[(ship, [0.0, armor / 2.0, 0.0], 0)]).await.unwrap(), vec![ship]);
    let later = combat::prepare_condition_with_fit(&db, ship, &fit.dogma).await.ok().unwrap();
    assert!((later.fractions()[1] - 0.5).abs() < 1e-9);
    drop((loser, later));
    assert!((system.ship_condition(ship).unwrap().1 - armor / 4.0).abs() < 1e-9);
    let ball = system.ball(ship).unwrap();
    assert_eq!(ball.owner_id, owner);
    assert_eq!(ball.char_id, None);
    assert!(!ball.interactive);
    assert_eq!(ball.pos, row.pos);
    let world = space::World::new(db.clone(), sde.clone(), 1);
    let identity = Identity { char_id: owner, ship_id: Some(ship), corp_id: 1, station_id: Some(station), system_id: None };
    let hull_name = sde.types.get(hull).unwrap().name.clone().unwrap_or_default();
    let slim_name = |ball: &Ball| ball.slim.iter().find(|(k, _)| *k == "name").map(|(_, v)| v.clone());
    for (stored, expected) in [(None, hull_name), (Some("夜航星·观测舰"), "夜航星·观测舰".to_string()), (Some(""), String::new())] {
        db.execute("UPDATE game.items SET name = $2 WHERE item_id = $1", &[&ship, &stored]).await.unwrap();
        let want = Value::unicode(expected);
        assert_eq!(slim_name(&selected(&identity, &db, &world, &sde, None, None, ship, row.pos).await.unwrap().ball).unwrap(), want);
        assert_eq!(slim_name(&super::piloted(&db, sde.clone(), &row, owner, 0.5).await.unwrap().ball).unwrap(), want);
        assert_eq!(slim_name(&unpiloted(&db, sde.clone(), &row).await.unwrap().ball).unwrap(), want);
    }
    let slim_kills = |ball: &Ball| ball.slim.iter().find(|(k, _)| *k == "kills").and_then(|(_, v)| v.as_int());
    for kills in [None, Some(123_456_789_012i64)] {
        if let Some(count) = kills {
            db.execute("INSERT INTO game.ship_kill_counts (ship_item_id, player_kills) VALUES ($1,$2)", &[&ship, &count]).await.unwrap();
        }
        let want = Some(kills.unwrap_or(0));
        assert_eq!(slim_kills(&selected(&identity, &db, &world, &sde, None, None, ship, row.pos).await.unwrap().ball), want);
        assert_eq!(slim_kills(&super::piloted(&db, sde.clone(), &row, owner, 0.5).await.unwrap().ball), want);
        assert_eq!(slim_kills(&unpiloted(&db, sde.clone(), &row).await.unwrap().ball), want);
    }
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let invalid_row = FreeShip { item_id: ship, type_id: hull, owner_id: owner, corporation_id: 1, alliance_id: 0, pos: [invalid, 2.0, 3.0] };
        assert!(unpiloted(&db, sde.clone(), &invalid_row).await.is_err());
        assert_eq!(dogma::save_conditions(&db, station, &ids, &[(ship, [invalid, 0.0, 0.0], 0)]).await.unwrap(), vec![ship]);
        assert!(combat::prepare_condition_with_fit(&db, ship, &fit.dogma).await.is_err());
    }
    assert_eq!(dogma::save_conditions(&db, station, &ids, &[(ship, [0.0, 0.0, 0.0], 0)]).await.unwrap(), vec![ship]);
    let mut flagged = crate::space::System::default();
    assert_eq!(infinity_storage::dao::characters::npc_control::set(&db, owner, account, Some(true)).await.unwrap(), Some(true));
    super::piloted(&db, sde.clone(), &row, owner, 0.5).await.unwrap().install(&mut flagged, |s, ball| s.insert(ball));
    assert_eq!(flagged.ship_assembly(ship), Some(assembly));
    flagged.install_condition_with_key(ship, prepared_pilot.condition.into_condition(), prepared_pilot.fit, Key::Ship);
    assert_eq!(flagged.ship_assembly(ship), Some(assembly));
    assert!(flagged.refresh_fitted_stats(ship));
    assert_eq!(flagged.ship_assembly(ship), Some(assembly));
    let generation = flagged.combat_membership_generation(ship).unwrap();
    let source = flagged.prepare_combat_source(ship, None, None, None, infinity_service::facts::FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
    assert_eq!(source.controller_assembly_id, Some(assembly));
    flagged.finish_combat_attempt(&source);
    assert!(flagged.npc_target_ignored(ship));
    let snapshot = flagged.combat_condition_snapshot(ship).unwrap();
    flagged.take(ship);
    let transferred = super::piloted(&db, sde.clone(), &row, owner, 0.5).await.unwrap();
    assert!(transferred.install_transfer(&mut flagged, |s, ball| s.insert(ball), snapshot, crate::space::combat::cargo::TransferSource::Captured));
    assert_eq!(flagged.ship_assembly(ship), Some(assembly));
    assert!(flagged.npc_target_ignored(ship));
    flagged.take(ship);
    let selected = selected(&identity, &db, &world, &sde, None, None, ship, row.pos).await.unwrap();
    assert_eq!(selected.assembly, Some(assembly));
    selected.install(&mut flagged, |s, ball| s.insert(ball));
    assert_eq!(flagged.ship_assembly(ship), Some(assembly));
    assert!(flagged.npc_target_ignored(ship));
    for invalid in [f64::NAN, f64::INFINITY] {
        assert!(dogma::set_override(&db, ship, ATTR_ARMOR_HP, invalid).await.unwrap());
        let invalid_fit = Fit::load_unpiloted(&db, sde.clone(), ship).await.ok().unwrap();
        assert!(combat::prepare_condition_with_fit(&db, ship, &invalid_fit.dogma).await.is_err());
    }
    assert!((ball.health[1] - 0.75).abs() < 1e-9);
    }).await;
    db.execute("DELETE FROM game.item_attributes WHERE item_id = $1", &[&ship]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE location_id = $1", &[&ship]).await.unwrap();
    db.execute("DELETE FROM game.items WHERE item_id = $1", &[&ship]).await.unwrap();
    db.execute("DELETE FROM game.skills WHERE character_id = $1", &[&owner]).await.unwrap();
    db.execute("DELETE FROM game.characters WHERE character_id = $1", &[&owner]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id = $1", &[&account]).await.unwrap();
    result.unwrap();
}
