//! Real database and character-policy coverage for retained fit loading.
use super::{Fit, Key, Location, Node};
use infinity_core::consts::dogma::ATTR_SKILL_LEVEL;
mod ship_stance;
#[test]
fn skill_level_uses_shared_points_formula_before_node_override() {
    // characterskills/util.py:20-25; incoming modifications to the derived
    // level are rejected by dogma/attributes/skillLevelAttribute.py:21-30.
    let level = infinity_social::skills::formulas::level_from_points(8000, 1.0);
    assert_eq!(level, 3);
    let node = super::Node {
        type_id: 1, data_position: None, location: super::Location::Char,
        online: true, active: false, overloaded: false, projected_effect: None, projection_resistance_attribute: None, receiver: None,
        charge_type: None, level: Some(level), overrides: vec![(ATTR_SKILL_LEVEL, 99.0)], cargo_unlimited: false, charge_values: vec![],
    };
    let mut fit = Fit::for_space_type(infinity_sde::testing::types::combat_fixture(infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, vec![]);
    fit.dogma.insert_node(Key::Skill(1), node);
    assert_eq!(fit.dogma.base(Key::Skill(1), ATTR_SKILL_LEVEL), 3.0);
}

#[test]
fn supplied_skill_level_comes_from_points_not_stored_level() {
    let skill = infinity_storage::dao::skills::training::Skill { type_id: 42, level: 5, skill_points: 8000 };
    let rank = 1.0;
    let level = infinity_social::skills::formulas::level_from_points(skill.skill_points, rank);
    assert_eq!(skill.level, 5);
    assert_eq!(level, 3);
}


#[tokio::test]
#[ignore = "requires a dedicated database with the retail SDE"]
async fn real_sde_prospective_drone_and_projection_receivers() {
    use super::{Fit, Key};
    use infinity_core::consts::{dogma::ATTR_AGILITY, dogma::ATTR_MASS, dogma::ATTR_MAX_VELOCITY, dogma::EFFECT_REMOTE_WEBIFIER_FALLOFF};
    use crate::services::effects::{projection::Projection, EffectKind};
    use std::sync::Arc;

    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    // Select the actual skill by SDE name; its node and passive index match an
    // owner fit loaded from the database.
    let skill_data = sde.types.iter().find(|t| t.name.as_deref() == Some("Drone Navigation"))
        .expect("Drone Navigation in SDE");
    let skill = skill_data.type_id;
    let drone = 2454; // Hobgoblin I
    let mut fit = Fit::for_space_type(sde.clone(), 587, vec![]);
    fit.dogma.include_drone(7, drone, vec![(ATTR_MAX_VELOCITY, 200.0), (1, 12.0)]);
    let unbonused = fit.dogma.value(Key::Drone(7), ATTR_MAX_VELOCITY);
    let drone_data = sde.types.get(drone).expect("Hobgoblin I in SDE");
    for attr in [ATTR_MASS, ATTR_AGILITY] {
        let actual = drone_data.fit_attribute(attr).filter(|value| *value > 0.0)
            .expect("combat drone must have positive SDE mass and agility");
        assert_eq!(fit.dogma.base(Key::Drone(7), attr), actual);
        assert_eq!(fit.dogma.value(Key::Drone(7), attr), actual);
    }
    let mut skill_node = Node { type_id: 1, data_position: None, location: Location::Char, online: true, active: false, overloaded: false, projected_effect: None, projection_resistance_attribute: None, receiver: None, charge_type: None, level: None, overrides: vec![], cargo_unlimited: false, charge_values: vec![] };
    skill_node.type_id = skill;
    skill_node.data_position = sde.types.position(skill);
    skill_node.level = Some(5);
    fit.dogma.insert_node(Key::Skill(skill), skill_node);
    assert!(skill_data.effects().iter().filter_map(|entry| sde.dogma.effect(entry.effect_id))
        .any(|effect| effect.effect_category.unwrap_or(0) == 0
            && effect.modifiers().iter().any(|modifier| modifier.modified == ATTR_MAX_VELOCITY)),
        "Drone Navigation must have a passive velocity modifier in the SDE");
    for entry in skill_data.effects() {
        if entry.effect_id == infinity_core::consts::dogma::EFFECT_SKILL { continue; }
        let Some(effect) = sde.dogma.effect(entry.effect_id) else { continue };
        if effect.effect_category.unwrap_or(0) != 0 { continue; }
        for (position, modifier) in effect.modifiers().iter().enumerate() {
            fit.dogma.passive_by_attribute.entry(modifier.modified).or_default().push(fit.dogma.passive_modifiers.len());
            fit.dogma.passive_modifiers.push((Key::Skill(skill), entry.effect_id, position));
        }
    }
    fit.dogma.memo.get_mut().unwrap().clear();
    let bonused = fit.dogma.value(Key::Drone(7), ATTR_MAX_VELOCITY);
    assert!(bonused > unbonused, "Drone Navigation must increase drone velocity");
    assert_eq!(fit.dogma.source_type(Key::Drone(7)), Some(drone));
    assert_eq!(fit.dogma.overrides(Key::Drone(7)), &[(1, 12.0), (ATTR_MAX_VELOCITY, 200.0)]);
    fit.dogma.include_drone(7, drone, vec![]);
    let fresh = fit.dogma.value(Key::Drone(7), ATTR_MAX_VELOCITY);
    assert_ne!(fresh, bonused);
    assert!(fresh > fit.dogma.base(Key::Drone(7), ATTR_MAX_VELOCITY));
    assert!(fit.dogma.overrides(Key::Drone(7)).is_empty());

    let web = sde.dogma.effect(EFFECT_REMOTE_WEBIFIER_FALLOFF).expect("web effect in SDE");
    let modifier = web.modifiers().iter().find(|m| m.domain == "targetID" && m.modified == ATTR_MAX_VELOCITY)
        .expect("web velocity modifier in SDE");
    let projection = Projection { source_ship: 1, kind: EffectKind::Modifiers, until_ms: i64::MAX,
        source: crate::services::effects::projection::ProjectionSource::Module(42), source_type: 587, effect_id: EFFECT_REMOTE_WEBIFIER_FALLOFF,
        values: vec![(modifier.modifying, -60.0)], charge_values: vec![], charge_type: None, resistance_attribute: None, scramble: None };
    let ship_before = fit.dogma.value(Key::Ship, ATTR_MAX_VELOCITY);
    Fit::insert_projections(&mut fit.dogma, Key::Drone(7), vec![projection.clone()]);
    fit.dogma.memo.get_mut().unwrap().clear();
    assert!(fit.dogma.value(Key::Drone(7), ATTR_MAX_VELOCITY) < fresh);
    assert_eq!(fit.dogma.value(Key::Ship, ATTR_MAX_VELOCITY), ship_before);
    Fit::insert_projections(&mut fit.dogma, Key::Ship, vec![projection]);
    fit.dogma.memo.get_mut().unwrap().clear();
    assert_eq!(fit.dogma.nodes()[&Key::Projected(42)].receiver, Some(Key::Drone(7)));
    assert_eq!(fit.dogma.nodes()[&Key::Projected(43)].receiver, Some(Key::Ship));
    assert!(fit.dogma.value(Key::Ship, ATTR_MAX_VELOCITY) < ship_before);
    assert!(fit.dogma.value(Key::Drone(7), ATTR_MAX_VELOCITY) < fresh);
    fit.replace_projections_for(Key::Drone(7), vec![], Some(1));
    assert_eq!(fit.dogma.value(Key::Drone(7), ATTR_MAX_VELOCITY), fresh);
    assert!(fit.dogma.value(Key::Ship, ATTR_MAX_VELOCITY) < ship_before);
    fit.replace_projections_for(Key::Ship, vec![], Some(2));
    assert_eq!(fit.dogma.value(Key::Ship, ATTR_MAX_VELOCITY), ship_before);
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn brain_snapshot_respects_activation_and_expiry() {
    use infinity_core::consts::{FLAG_BOOSTER, FLAG_IMPLANT};
    use infinity_storage::dao::items::fit::brain_items;
    use crate::services::tests::fixture;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let row = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_activated_at,brain_expires_at,brain_effect_ids) VALUES (1,$1,$1,$2,true,10,20,ARRAY[7,3]) RETURNING item_id", &[&f.character, &FLAG_BOOSTER]).await.unwrap();
    let booster: i64 = row.get("item_id");
    let row = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_activated_at,brain_expires_at) VALUES (1,$1,$1,$2,true,10,20) RETURNING item_id", &[&f.character, &FLAG_IMPLANT]).await.unwrap();
    let implant: i64 = row.get("item_id");
    for (time, present) in [(9, false), (10, true), (19, true), (20, false)] {
        let items = brain_items(&db, f.character, time).await.unwrap();
        assert_eq!(items.iter().any(|item| item.item_id == booster), present);
        assert!(items.iter().any(|item| item.item_id == implant));
    }
    db.execute("UPDATE game.items SET brain_activated_at=NULL,brain_expires_at=NULL WHERE item_id=$1", &[&booster]).await.unwrap();
    assert!(brain_items(&db, f.character, 100).await.unwrap().iter().any(|item| item.item_id == booster));
    fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn selected_booster_effect_changes_fit_and_wire_brain() {
    use infinity_core::consts::FLAG_BOOSTER;
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let mut exercised = false;
    'types: for data in c.sde.types.iter() {
        if data.attribute(infinity_core::consts::dogma::ATTR_BOOSTERNESS).is_none() { continue; }
        for entry in data.effects() {
            let Some(effect) = c.sde.dogma.effect(entry.effect_id) else { continue };
            if effect.effect_category.unwrap_or(0) != 0 || !effect.fitting_usage_chance_attribute_id.is_some_and(|id| data.attribute(id).is_some()) { continue; }
            for modifier in effect.modifiers() {
                if modifier.modified == modifier.modifying || !matches!(modifier.op, 2 | 3 | 4 | 6) { continue; }
                let row = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_effect_ids) VALUES ($1,$2,$2,$3,true,ARRAY[]::integer[]) RETURNING item_id", &[&data.type_id, &f.character, &FLAG_BOOSTER]).await.unwrap();
                let item: i64 = row.get("item_id");
                db.execute("INSERT INTO game.item_attributes (item_id,attribute_id,value) VALUES ($1,$2,10)", &[&item, &modifier.modifying]).await.unwrap();
                let before = super::Fit::load_character_at(&db, c.sde.clone(), f.character, 10).await.unwrap_or_else(|_| panic!("loading unselected fit"));
                let source = super::Key::Booster(item);
                let mut absent = true;
                before.dogma.brain_modifiers(|key, m| {
                    if key == source && std::ptr::eq(m, modifier) { absent = false; }
                });
                db.execute("UPDATE game.items SET brain_effect_ids=ARRAY[$2::integer] WHERE item_id=$1", &[&item, &effect.effect_id]).await.unwrap();
                let after = super::Fit::load_character_at(&db, c.sde.clone(), f.character, 10).await.unwrap_or_else(|_| panic!("loading selected fit"));
                let mut present = false;
                after.dogma.brain_modifiers(|key, m| {
                    if key == source && std::ptr::eq(m, modifier) { present = true; }
                });
                for target in [super::Key::Char, super::Key::Ship, source] {
                    if before.dogma.value(target, modifier.modified) != after.dogma.value(target, modifier.modified) {
                        assert!(absent && present);
                        exercised = true;
                        break;
                    }
                }
                db.execute("DELETE FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
                if exercised { break 'types; }
            }
        }
    }
    fixture::cleanup(&db, f).await.unwrap();
    assert!(exercised, "no effective chance modifier was found in the test SDE");
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn expert_fit_projects_virtual_level_and_dogma_sp_without_mutating_training() {
    use std::sync::Arc;
    use infinity_core::consts::dogma::{ATTR_SKILL_LEVEL, ATTR_SKILL_POINTS};
    use crate::services::tests::fixture;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let definition = sde.expert_systems.iter().find(|definition| definition.skills.first().is_some()).expect("expert definition with skills");
    let (skill_type, virtual_level) = definition.skills[0];
    let expert_type = definition.type_id;
    let rank = sde.types.get(skill_type).and_then(|skill| skill.fit_attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT)).expect("skill rank in SDE");
    let trained_points = infinity_social::skills::formulas::sp_for_level(rank, 1);
    db.execute("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,1,$3)", &[&f.character, &skill_type, &trained_points]).await.unwrap();
    db.execute("INSERT INTO game.character_expert_systems (character_id,type_id,installed_at,expires_at) VALUES ($1,$2,100,300)", &[&f.character, &expert_type]).await.unwrap();
    let before = super::Fit::load_character_at(&db, sde.clone(), f.character, 99).await.unwrap();
    let after = super::Fit::load_character_at(&db, sde.clone(), f.character, 200).await.unwrap();
    assert_eq!(before.dogma.value(super::Key::Skill(skill_type), ATTR_SKILL_LEVEL), 1.0);
    assert_eq!(after.dogma.value(super::Key::Skill(skill_type), ATTR_SKILL_LEVEL), f64::from(virtual_level));
    assert_eq!(before.dogma.value(super::Key::Skill(skill_type), ATTR_SKILL_POINTS), trained_points as f64);
    assert_eq!(after.dogma.value(super::Key::Skill(skill_type), ATTR_SKILL_POINTS), infinity_social::skills::formulas::sp_for_level(rank, i64::from(virtual_level)).max(trained_points) as f64);
    let stored: i64 = db.query_one("SELECT skill_points FROM game.skills WHERE character_id=$1 AND type_id=$2", &[&f.character, &skill_type]).await.unwrap().get("skill_points");
    assert_eq!(stored, trained_points);
    fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn expert_only_skills_apply_passives_once_and_expire() {
    use super::{Fit, Key};
    use crate::services::tests::fixture;
    use infinity_core::consts::{SKILL_SOCIAL, dogma::{ATTR_SKILL_LEVEL, ATTR_SKILL_TIME_CONSTANT, ATTR_SOCIAL_MUTATOR}};
    use std::sync::Arc;

    // SDE: Social/socialMutator and Negotiation/negotiationBonus.
    const SKILL_ATTRIBUTES: [(i32, i32); 2] = [(SKILL_SOCIAL, ATTR_SOCIAL_MUTATOR), (3356, 437)];
    // SDE: character negotiationPercentage, modified by effect 404.
    const NEGOTIATION_PERCENTAGE: i32 = 355;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let definition = sde.expert_systems.iter().find(|definition| {
        !definition.hidden && !definition.retired && SKILL_ATTRIBUTES.iter().all(|&(skill, _)| {
            definition.skills.iter().any(|&(kind, level)| kind == skill && level > 1)
        })
    }).expect("expert definition granting Social and Negotiation above level one");
    let granted = |skill| definition.skills.iter().find(|&&(kind, _)| kind == skill).unwrap().1;
    db.execute("INSERT INTO game.character_expert_systems (character_id,type_id,installed_at,expires_at) VALUES ($1,$2,100,300)", &[&f.character, &definition.type_id]).await.unwrap();

    let virtual_only = Fit::load_character_at(&db, sde.clone(), f.character, 200).await.unwrap();
    let expired_only = Fit::load_character_at(&db, sde.clone(), f.character, 300).await.unwrap();
    for &(skill, attribute) in &SKILL_ATTRIBUTES {
        assert_eq!(virtual_only.dogma.value(Key::Skill(skill), ATTR_SKILL_LEVEL), f64::from(granted(skill)));
        assert_eq!(virtual_only.dogma.value(Key::Skill(skill), attribute), 5.0 * f64::from(granted(skill)));
        assert_eq!(expired_only.dogma.value(Key::Skill(skill), attribute), 0.0);
    }
    let negotiation = SKILL_ATTRIBUTES[1].0;
    let expected = 1.0 + 5.0 * f64::from(granted(negotiation)) / 100.0;
    assert!((virtual_only.dogma.value(Key::Char, NEGOTIATION_PERCENTAGE) - expected).abs() < 1e-9);
    assert_eq!(expired_only.dogma.value(Key::Char, NEGOTIATION_PERCENTAGE), 1.0);

    for &(skill, _) in &SKILL_ATTRIBUTES {
        let rank = sde.types.get(skill).and_then(|data| data.fit_attribute(ATTR_SKILL_TIME_CONSTANT)).expect("skill rank");
        let points = infinity_social::skills::formulas::sp_for_level(rank, 1);
        db.execute("INSERT INTO game.skills (character_id,type_id,level,skill_points) VALUES ($1,$2,1,$3)", &[&f.character, &skill, &points]).await.unwrap();
    }
    let mixed = Fit::load_character_at(&db, sde.clone(), f.character, 200).await.unwrap();
    let fallback = Fit::load_character_at(&db, sde.clone(), f.character, 300).await.unwrap();
    for &(skill, attribute) in &SKILL_ATTRIBUTES {
        assert_eq!(mixed.dogma.value(Key::Skill(skill), attribute), virtual_only.dogma.value(Key::Skill(skill), attribute));
        assert_eq!(fallback.dogma.value(Key::Skill(skill), ATTR_SKILL_LEVEL), 1.0);
        assert_eq!(fallback.dogma.value(Key::Skill(skill), attribute), 5.0);
        let stored = db.query_one("SELECT level,skill_points FROM game.skills WHERE character_id=$1 AND type_id=$2", &[&f.character, &skill]).await.unwrap();
        let rank = sde.types.get(skill).and_then(|data| data.fit_attribute(ATTR_SKILL_TIME_CONSTANT)).unwrap();
        assert_eq!(stored.get::<_, i32>("level"), 1);
        assert_eq!(stored.get::<_, i64>("skill_points"), infinity_social::skills::formulas::sp_for_level(rank, 1));
    }
    assert!((mixed.dogma.value(Key::Char, NEGOTIATION_PERCENTAGE) - expected).abs() < 1e-9);
    assert!((fallback.dogma.value(Key::Char, NEGOTIATION_PERCENTAGE) - 1.05).abs() < 1e-9);
    fixture::cleanup(&db, f).await.unwrap();
}
