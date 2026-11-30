use crate::services::fit::Fit;
use infinity_social::skills::{formulas, timeline::{plan_tx, AdvancePlan, Event}, training};
use infinity_core::consts::dogma::CHAR_ATTRIBUTES;
use infinity_dogma::Key;
use infinity_service::call::db_err;
use infinity_storage::dao::skills::training::Skill;
use std::{collections::HashMap, sync::Arc};
use infinity_core::consts::FLAG_BOOSTER;
use infinity_storage::dao::skills::queue::QueueEntry;

async fn plan(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, char_id: i64, through: i64) -> AdvancePlan {
    db.transaction(|tx, _: &mut crate::db::outbox::Outbox| {
        let sde = Arc::clone(sde);
        Box::pin(async move {
            infinity_storage::dao::characters::selection::lock_character(tx, char_id).await.map_err(db_err)?;
            plan_tx(tx, &sde, char_id, through).await
        })
    }, |plan, outbox| async move {
        assert!(outbox.into_entries().is_empty());
        Ok(plan)
    }).await.unwrap_or_else(|_| panic!("planning timeline"))
}

async fn fingerprint(db: &crate::db::Db, char_id: i64) -> String {
    let job = format!("skills.complete:{char_id}");
    db.query_one("SELECT (SELECT COALESCE(string_agg(row_to_json(s)::text, '' ORDER BY type_id), '') FROM game.skills s WHERE character_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(q)::text, '' ORDER BY position), '') FROM game.skill_queue q WHERE character_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(i)::text, '' ORDER BY item_id), '') FROM game.items i WHERE owner_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(a)::text, '' ORDER BY a.item_id,a.attribute_id), '') FROM game.item_attributes a LEFT JOIN game.items i ON i.item_id=a.item_id WHERE i.owner_id=$1 OR a.item_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(h)::text, '' ORDER BY history_id), '') FROM game.skill_history h WHERE character_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(j)::text, '' ORDER BY job_id), '') FROM game.jobs j WHERE job_id=$2) AS fingerprint", &[&char_id, &job]).await.unwrap().get("fingerprint")
}


#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn planning_preserves_database_and_uses_same_fit() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let skills = infinity_storage::dao::skills::training::current(&db, f.character).await.unwrap();
    let persisted = Fit::load_character_at(&db, c.sde.clone(), f.character, 100).await.unwrap_or_else(|_| panic!("loading persisted fit"));
    let installations = infinity_storage::dao::skills::expert_systems::all(&db, f.character).await.unwrap();
    let projected = Fit::load_character_with_skills_at(&db, c.sde.clone(), f.character, 100, &skills, &installations).await.unwrap_or_else(|_| panic!("loading projected fit"));
    for attr in CHAR_ATTRIBUTES {
        assert_eq!(persisted.dogma.value(Key::Char, attr as i32), projected.dogma.value(Key::Char, attr as i32));
    }
    let queue = infinity_storage::dao::skills::queue::list(&db, f.character).await.unwrap();
    let brain = infinity_storage::dao::items::brain::list(&db, f.character).await.unwrap();
    let before = fingerprint(&db, f.character).await;
    let plan = plan(&db, &c.sde, f.character, 100).await;
    assert_eq!(plan.char_id, f.character);
    assert_eq!(fingerprint(&db, f.character).await, before);
    assert_eq!(plan.initial_skills.len(), skills.len());
    assert!(plan.queue == queue);
    assert_eq!(plan.initial_brain.len(), brain.len());
    let after_skills = infinity_storage::dao::skills::training::current(&db, f.character).await.unwrap();
    let after_queue = infinity_storage::dao::skills::queue::list(&db, f.character).await.unwrap();
    let after_brain = infinity_storage::dao::items::brain::list(&db, f.character).await.unwrap();
    assert!(after_skills == skills);
    assert!(after_queue == queue);
    assert_eq!(after_brain.len(), brain.len());
    fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn training_booster_expiry_banks_only_until_expiry() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let existing = infinity_storage::dao::skills::training::current(&db, f.character).await.unwrap();
    let baseline: i64 = existing.iter().map(|skill| skill.skill_points).sum();
    let mut exercised = false;
    'types: for data in c.sde.types.iter() {
        if data.attribute(infinity_core::consts::dogma::ATTR_BOOSTERNESS).is_none() { continue; }
        for entry in data.effects() {
            let Some(effect) = c.sde.dogma.effect(entry.effect_id) else { continue };
            if effect.effect_category.unwrap_or(0) != 0 { continue; }
            for modifier in effect.modifiers() {
                if !CHAR_ATTRIBUTES.contains(&(modifier.modified as i64)) || modifier.modified == modifier.modifying { continue; }
                let expiry = infinity_core::consts::FILETIME_MINUTE * 10;
                let start = infinity_core::consts::FILETIME_SECOND;
                let item: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_activated_at,brain_expires_at,brain_effect_ids) VALUES ($1,$2,$2,$3,true,$4,$5,ARRAY[$6::integer]) RETURNING item_id", &[&data.type_id, &f.character, &FLAG_BOOSTER, &start, &expiry, &effect.effect_id]).await.unwrap().get("item_id");
                db.execute("INSERT INTO game.item_attributes (item_id,attribute_id,value) VALUES ($1,$2,10)", &[&item, &modifier.modifying]).await.unwrap();
                let before = Fit::load_character_at(&db, c.sde.clone(), f.character, expiry - 1).await.unwrap_or_else(|_| panic!("loading active booster"));
                let after = Fit::load_character_at(&db, c.sde.clone(), f.character, expiry).await.unwrap_or_else(|_| panic!("loading expired booster"));
                let old: HashMap<_, _> = CHAR_ATTRIBUTES.iter().map(|&id| (id, before.dogma.value(Key::Char, id as i32))).collect();
                let new: HashMap<_, _> = CHAR_ATTRIBUTES.iter().map(|&id| (id, after.dogma.value(Key::Char, id as i32))).collect();
                if old != new {
                    for skill in c.sde.types.iter().filter(|skill| skill.attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT).is_some() && !existing.iter().any(|row| row.type_id == skill.type_id) && infinity_social::skills::requirements::requirements(&c.sde, skill.type_id).next().is_none()) {
                        if !c.sde.dogma.attributes_by_name("primaryAttribute").chain(c.sde.dogma.attributes_by_name("secondaryAttribute"))
                            .filter_map(|attribute| skill.attribute(attribute.attribute_id))
                            .any(|id| old.get(&(id as i64)).zip(new.get(&(id as i64))).is_some_and(|(before, after)| before > after)) { continue; }
                        infinity_storage::dao::skills::training::starting_skill(&db, f.character, skill.type_id, 0, 0).await.unwrap();
                        let fences = crate::services::effects::online::capture_online_fences(&c.world, &[f.character]).await;
                        let skill_id = skill.type_id;
                        db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox<crate::services::effects::online::OnlineChanged>| {
                            let sde = c.sde.clone(); let fences = fences.clone();
                            Box::pin(async move { training::save_queue_tx(tx, outbox, &sde, &fences, f.character, vec![(0, i64::from(skill_id), 1)], true, true, start, Default::default(), &[]).await.map(|_| ()) })
                        }, |(), _| std::future::ready(Ok::<_, infinity_service::call::CallError>(()))).await.unwrap();
                        let old_row = infinity_storage::dao::skills::queue::list(&db, f.character).await.unwrap().remove(0);
                        let Some(old_end) = old_row.end_time else { continue };
                        if old_end <= expiry { continue; }
                        let before = fingerprint(&db, f.character).await;
                        let projected = plan(&db, &c.sde, f.character, expiry + infinity_core::consts::FILETIME_SECOND).await;
                        let banked = training::points_at(old_row.start_sp, old_row.dest_sp, start, old_end, expiry);
                        assert!(banked > old_row.start_sp && banked + 1 < old_row.dest_sp);
                        assert_eq!(fingerprint(&db, f.character).await, before);
                        assert!(projected.brain_changed && projected.boosters_changed && projected.queue_changed);
                        assert_eq!(projected.queue[0].start_sp, banked);
                        assert_eq!(projected.skills.iter().find(|s| s.type_id == skill.type_id).unwrap().skill_points, banked);
                        assert_eq!(projected.queue[0].start_time, Some(expiry));
                        assert!(projected.queue[0].end_time.unwrap() > old_end);
                        assert!(projected.trained_points().unwrap_or_else(|_| panic!("projecting points")) <= baseline + training::points_at(old_row.start_sp, old_row.dest_sp, start, old_end, expiry + infinity_core::consts::FILETIME_SECOND));
                        let higher = banked + 1;
                        db.execute("UPDATE game.skills SET skill_points=$3 WHERE character_id=$1 AND type_id=$2", &[&f.character, &skill.type_id, &higher]).await.unwrap();
                        let already_banked = plan(&db, &c.sde, f.character, expiry).await;
                        assert_eq!(already_banked.queue[0].start_sp, higher);
                        assert_eq!(already_banked.skills.iter().find(|s| s.type_id == skill.type_id).unwrap().skill_points, higher);
                        assert!(infinity_storage::dao::skills::queue::list(&db, f.character).await.unwrap() == vec![old_row]);
                        assert!(infinity_storage::dao::items::brain::get(&db, f.character, item).await.unwrap().is_some());
                        exercised = true;
                        break;
                    }
                }
                db.execute("DELETE FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
                if exercised { break 'types; }
            }
        }
    }
    crate::scheduler::cancel(&db, &format!("{}:{}", infinity_social::skills::completion::KIND, f.character)).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
    assert!(exercised, "no training booster and compatible skill found in test SDE");
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn zero_rate_queue_recovers_at_real_booster_expiry_and_completes_after() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let primary = c.sde.dogma.attributes_by_name("primaryAttribute").next().unwrap().attribute_id;
    let secondary = c.sde.dogma.attributes_by_name("secondaryAttribute").next().unwrap().attribute_id;
    let existing = infinity_storage::dao::skills::training::current(&db, f.character).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        // One real candidate for both phases, chosen in memory before any fixture
        // row exists: the lowest-type_id passive ItemModifier booster that adds to a
        // training attribute, and the lowest-type_id untrained skill whose primary
        // or secondary attribute is the modified one.
        let (type_id, effect_id, modifying, modified) = c.sde.types.iter().filter(|t| t.attribute(infinity_core::consts::dogma::ATTR_BOOSTERNESS).is_some())
            .flat_map(|t| t.effects().iter().filter_map(|e| c.sde.dogma.effect(e.effect_id)).filter(|e| e.effect_category.unwrap_or(0) == 0).flat_map(move |e| e.modifiers().iter().map(move |m| (t.type_id, e.effect_id, m))))
            .filter(|(_, _, m)| CHAR_ATTRIBUTES.contains(&(m.modified as i64)) && m.modified != m.modifying && m.func == "ItemModifier" && m.domain == "charID" && m.op == infinity_core::consts::dogma::operations::OP_MOD_ADD)
            .min_by_key(|candidate| candidate.0).map(|(type_id, effect_id, m)| (type_id, effect_id, m.modifying, m.modified))
            .unwrap_or_else(|| panic!("no passive charID ItemModifier booster on a training attribute in test SDE"));
        // The fixture must zero the booster's other real training-attribute bonuses.
        let modifiers = c.sde.types.get(type_id).expect("chosen booster type").effects().iter().filter_map(|e| c.sde.dogma.effect(e.effect_id)).filter(|e| e.effect_category.unwrap_or(0) == 0).flat_map(|e| e.modifiers().iter()).filter(|m| CHAR_ATTRIBUTES.contains(&(m.modified as i64)) && m.modified != m.modifying && m.func == "ItemModifier" && m.domain == "charID" && m.op == infinity_core::consts::dogma::operations::OP_MOD_ADD).collect::<Vec<_>>();
        for m in &modifiers { assert!(m.modifying != modifying || m.modified == modified, "type {type_id} attribute {modifying} also modifies training attribute {}", m.modified); }
        let neutral = modifiers.iter().map(|m| m.modifying).filter(|&a| a != modifying).collect::<std::collections::BTreeSet<_>>();
        let skill = c.sde.types.iter().filter(|s| s.attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT).is_some() && !existing.iter().any(|row| row.type_id == s.type_id) && infinity_social::skills::requirements::requirements(&c.sde, s.type_id).next().is_none()
                && [primary, secondary].into_iter().any(|a| s.attribute(a) == Some(f64::from(modified))))
            .min_by_key(|s| s.type_id).map(|s| s.type_id)
            .unwrap_or_else(|| panic!("no untrained skill on modified attribute {modified} in test SDE"));
        let expiry = infinity_core::consts::FILETIME_MINUTE * 10;
        let start = infinity_core::consts::FILETIME_SECOND;
        for (attr_value, boosted) in [(20.0f64, false), (-20.0, true)].into_iter() {
            let item: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_activated_at,brain_expires_at,brain_effect_ids) VALUES ($1,$2,$2,$3,true,$4,$5,ARRAY[$6::integer]) RETURNING item_id", &[&type_id, &f.character, &FLAG_BOOSTER, &start, &expiry, &effect_id]).await.unwrap().get("item_id");
            db.execute("INSERT INTO game.item_attributes (item_id,attribute_id,value) VALUES ($1,$2,$3)", &[&item, &modifying, &attr_value]).await.unwrap();
            for attr in &neutral { db.execute("INSERT INTO game.item_attributes (item_id,attribute_id,value) VALUES ($1,$2,$3)", &[&item, attr, &0.0]).await.unwrap(); }
            // Only the booster's modified attribute carries a base: for
            // positive -> zero it is 0 (booster supplies the rate), for
            // zero -> positive it is 20 (a -20 override cancels it).
            let mut bases = vec![0i32; CHAR_ATTRIBUTES.len()];
            bases[CHAR_ATTRIBUTES.iter().position(|&id| id == i64::from(modified)).expect("modified attribute is a training attribute")] = if boosted { 20 } else { 0 };
            db.execute("INSERT INTO game.character_respec (character_id, bases, free_respecs) VALUES ($1, $2, 0) ON CONFLICT (character_id) DO UPDATE SET bases = EXCLUDED.bases", &[&f.character, &bases]).await.unwrap();
            let active = Fit::load_character_at(&db, c.sde.clone(), f.character, expiry - 1).await.unwrap_or_else(|_| panic!("loading active booster"));
            let expired = Fit::load_character_at(&db, c.sde.clone(), f.character, expiry).await.unwrap_or_else(|_| panic!("loading expired booster"));
            let live: HashMap<_, _> = CHAR_ATTRIBUTES.iter().map(|&id| (id, active.dogma.value(Key::Char, id as i32))).collect();
            let dead: HashMap<_, _> = CHAR_ATTRIBUTES.iter().map(|&id| (id, expired.dogma.value(Key::Char, id as i32))).collect();
            let (want_live, want_dead) = if boosted { (0.0, 20.0) } else { (20.0, 0.0) };
            let want = |value| CHAR_ATTRIBUTES.iter().map(|&id| (id, if id == i64::from(modified) { value } else { 0.0 })).collect::<HashMap<_, _>>();
            assert_eq!((&live, &dead), (&want(want_live), &want(want_dead)), "live attributes {live:?} dead attributes {dead:?}");
            infinity_storage::dao::skills::training::starting_skill(&db, f.character, skill, 0, 0).await.unwrap();
            let fences = crate::services::effects::online::capture_online_fences(&c.world, &[f.character]).await;
            db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox<crate::services::effects::online::OnlineChanged>| {
                let sde = c.sde.clone(); let fences = fences.clone();
                Box::pin(async move { training::save_queue_tx(tx, outbox, &sde, &fences, f.character, vec![(0, i64::from(skill), 1)], true, true, start, Default::default(), &[]).await.map(|_| ()) })
            }, |(), _| std::future::ready(Ok::<_, infinity_service::call::CallError>(()))).await.unwrap();
            let row = infinity_storage::dao::skills::queue::list(&db, f.character).await.unwrap().remove(0);
            if boosted {
                assert_eq!((row.start_time, row.end_time), (Some(start), None), "queue entry must stay blocked under live attributes");
                let projected = plan(&db, &c.sde, f.character, expiry - 1).await;
                assert!(!projected.queue_changed && projected.queue == vec![row.clone()]);
                assert_eq!(projected.skills.iter().find(|s| s.type_id == skill).unwrap().skill_points, 0);
                let projected = plan(&db, &c.sde, f.character, expiry).await;
                assert_eq!((projected.queue[0].start_sp, projected.queue[0].start_time), (0, Some(expiry)));
                let finite_end = projected.queue[0].end_time.expect("expired booster restores finite training");
                assert!(finite_end > expiry);
                assert_eq!(projected.skills.iter().find(|s| s.type_id == skill).unwrap().skill_points, 0);
                let projected = plan(&db, &c.sde, f.character, finite_end).await;
                assert!(projected.queue.is_empty());
                assert!(projected.events.iter().any(|event| matches!(event, Event::Completion(done) if done.type_id == skill && done.end_time == finite_end)));
            } else {
                // Positive -> zero: banks the finite interval at expiry, then stalls.
                let finite_end = row.end_time.expect("live booster gives finite completion");
                assert!(finite_end > expiry, "queue entry must still be training at booster expiry under live attributes {live:?}");
                let projected = plan(&db, &c.sde, f.character, expiry).await;
                let banked = training::points_at(row.start_sp, row.dest_sp, start, finite_end, expiry);
                assert!(banked > 0 && banked < row.dest_sp, "banked points must be a strict partial interval under live attributes {live:?}");
                assert_eq!((projected.queue[0].start_time, projected.queue[0].end_time), (Some(expiry), None));
                assert_eq!(projected.skills.iter().find(|s| s.type_id == skill).unwrap().skill_points, banked);
                let projected = plan(&db, &c.sde, f.character, expiry + infinity_core::consts::FILETIME_MINUTE).await;
                assert_eq!((projected.queue[0].start_sp, projected.queue[0].end_time), (banked, None));
                assert_eq!(projected.skills.iter().find(|s| s.type_id == skill).unwrap().skill_points, banked);
            }
            db.execute("DELETE FROM game.items WHERE item_id=$1", &[&item]).await.unwrap();
            infinity_storage::dao::skills::queue::clear(&db, f.character).await.unwrap();
            infinity_storage::dao::skills::training::remove(&db, f.character, &[skill]).await.unwrap();
        }
    }).await;
    crate::scheduler::cancel(&db, &format!("{}:{}", infinity_social::skills::completion::KIND, f.character)).await.unwrap();
    let cleanup = crate::tests::catch_scenario(async { fixture::cleanup(&db, f).await.unwrap() }).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
    if let Err(panic) = cleanup { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn completion_precedes_equal_expiry_and_harmless_expiries_preserve_queue() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let existing = infinity_storage::dao::skills::training::current(&db, f.character).await.unwrap();
    let skill = c.sde.types.iter().find(|s| s.attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT).is_some() && !existing.iter().any(|r| r.type_id == s.type_id)).unwrap();
    infinity_storage::dao::skills::training::starting_skill(&db, f.character, skill.type_id, 0, 0).await.unwrap();
    let first = QueueEntry { position: 0, type_id: skill.type_id, to_level: 1, start_sp: 0, dest_sp: 100, start_time: Some(1), end_time: Some(100) };
    let second = QueueEntry { position: 1, type_id: skill.type_id, to_level: 2, start_sp: 100, dest_sp: 200, start_time: Some(100), end_time: Some(300) };
    infinity_storage::dao::skills::queue::insert_many(&db, f.character, std::slice::from_ref(&first)).await.unwrap();
    infinity_storage::dao::skills::queue::insert_many(&db, f.character, std::slice::from_ref(&second)).await.unwrap();
    for expiry in [100i64, 100, 200] {
        db.execute("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_expires_at) VALUES (1,$1,$1,$2,true,$3)", &[&f.character, &FLAG_BOOSTER, &expiry]).await.unwrap();
    }
    let plan = plan(&db, &c.sde, f.character, 250).await;
    assert!(matches!(&plan.events[0], Event::Completion(c) if c.end_time == 100 && c.type_id == skill.type_id));
    assert!(matches!(&plan.events[1], Event::Expiry { at: 100, items } if items.len() == 2));
    assert!(matches!(&plan.events[2], Event::Expiry { at: 200, items } if items.len() == 1));
    let mut expected = second.clone();
    expected.position = 0;
    assert!(plan.queue == vec![expected]);
    assert!(infinity_storage::dao::skills::queue::list(&db, f.character).await.unwrap() == vec![first, second]);
    fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn expiry_before_and_after_completion_and_empty_queue() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    infinity_storage::dao::skills::training::starting_skill(&db, f.character, 1, 0, 0).await.unwrap();
    let row = QueueEntry { position: 0, type_id: 1, to_level: 1, start_sp: 0, dest_sp: 100, start_time: Some(1), end_time: Some(200) };
    infinity_storage::dao::skills::queue::insert_many(&db, f.character, std::slice::from_ref(&row)).await.unwrap();
    for expiry in [100i64, 300] {
        db.execute("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_expires_at) VALUES (1,$1,$1,$2,true,$3)", &[&f.character, &FLAG_BOOSTER, &expiry]).await.unwrap();
    }
    let before = fingerprint(&db, f.character).await;
    let active = plan(&db, &c.sde, f.character, 150).await;
    assert!(matches!(&active.events[..], [Event::Expiry { at: 100, .. }]));
    assert!(active.queue == vec![row.clone()]);
    assert!(!active.queue_changed && active.brain_changed && active.boosters_changed);
    let all = plan(&db, &c.sde, f.character, 350).await;
    assert!(matches!(&all.events[..], [Event::Expiry { at: 100, .. }, Event::Completion(c), Event::Expiry { at: 300, .. }] if c.end_time == 200));
    assert!(all.queue.is_empty());
    assert_eq!(fingerprint(&db, f.character).await, before);
    db.execute("DELETE FROM game.skill_queue WHERE character_id=$1", &[&f.character]).await.unwrap();
    let empty = plan(&db, &c.sde, f.character, 350).await;
    assert!(matches!(&empty.events[..], [Event::Expiry { at: 100, .. }, Event::Expiry { at: 300, .. }]));
    assert!(!empty.queue_changed && empty.brain_changed && empty.boosters_changed);
    fixture::cleanup(&db, f).await.unwrap();
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn supplied_skill_points_change_an_applicable_modifier() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let mut found = false;
    'skills: for data in c.sde.types.iter() {
        let Some(rank) = data.attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT) else { continue };
        if rank <= 0.0 { continue; }
        for entry in data.effects() {
            let Some(effect) = c.sde.dogma.effect(entry.effect_id) else { continue };
            for modifier in effect.modifiers() {
                let low = [Skill { type_id: data.type_id, level: 1, skill_points: formulas::sp_for_level(rank, 1) }];
                let high = [Skill { type_id: data.type_id, level: 5, skill_points: formulas::sp_for_level(rank, 5) }];
                let a = Fit::load_character_with_skills_at(&db, c.sde.clone(), f.character, 100, &low, &[]).await.unwrap_or_else(|_| panic!("loading lower skill"));
                let b = Fit::load_character_with_skills_at(&db, c.sde.clone(), f.character, 100, &high, &[]).await.unwrap_or_else(|_| panic!("loading higher skill"));
                if a.dogma.value(Key::Char, modifier.modified) != b.dogma.value(Key::Char, modifier.modified) {
                    found = true;
                    break 'skills;
                }
            }
        }
    }
    fixture::cleanup(&db, f).await.unwrap();
    assert!(found, "test SDE has no applicable level-sensitive character modifier");
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn training_precedes_expert_expiry_at_equal_time() {
    use crate::services::tests::{client, fixture};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let (c, _peer) = client(db.clone(), f.character).await;
    let skill = c.sde.types.iter().find(|ty| ty.attribute(infinity_core::consts::dogma::ATTR_SKILL_TIME_CONSTANT).is_some()).unwrap().type_id;
    infinity_storage::dao::skills::training::starting_skill(&db, f.character, skill, 0, 0).await.unwrap();
    infinity_storage::dao::skills::queue::insert_many(&db, f.character, std::slice::from_ref(&QueueEntry { position: 0, type_id: skill, to_level: 5, start_sp: 0, dest_sp: 100, start_time: Some(10), end_time: Some(20) })).await.unwrap();
    infinity_storage::dao::skills::expert_systems::insert(&db, f.character, 1, 10, 20).await.unwrap();
    let projected = plan(&db, &c.sde, f.character, 20).await;
    assert!(matches!(projected.events.as_slice(), [Event::Completion(_), Event::ExpertExpiry { .. }]));
    assert_eq!(projected.initial_installations.len(), 1);
    db.execute("DELETE FROM game.character_expert_systems WHERE character_id=$1", &[&f.character]).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
}
