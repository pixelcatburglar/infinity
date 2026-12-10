//! Root-dispatch Alpha skill and queue contracts, with real brain notification bytes.
//! Expectations are frozen before the first captured call from startup SDE and
//! authored trained rows. No captured response is used as its own oracle.
use super::*;
use infinity_core::consts::dogma::{ATTR_SKILL_LEVEL, MAX_SKILL_LEVEL};
use infinity_dogma::Key;

fn has_skill_bonus(effects: &[Value], skill: i32, bonus: f64) -> bool {
    effects.iter().any(|effect| {
        let Value::Reduce { data, .. } = effect else { return false };
        let state = &data.items().unwrap()[2];
        state.get("skills").and_then(Value::items).is_some_and(|ids| ids.contains(&Value::Int(i64::from(skill))))
            && state.get("value").and_then(Value::as_float) == Some(bonus)
    })
}

#[tokio::test]
#[ignore = "requires dedicated initialized INFINITY_TEST_DATABASE_URL; optional ALPHA_CLONE_CAPTURE_DIR and SOURCE_RECEIPT"]
async fn default_omega_alpha_caps_and_upgrade_preserve_trained_skills() {
    let mut s = Scene::new().await;
    let result = crate::tests::catch_scenario(async {
        let ty = s.client.sde.types.iter().find(|t| t.name.as_deref() == Some("Evasive Maneuvering")
            && t.category_id == Some(CATEGORY_SKILL)).expect("published evasive maneuvering skill");
        let skill = ty.type_id;
        let race = learned::race(&s.client.db, s.fixture.character).await.unwrap().unwrap();
        let cap = s.client.sde.clone_grades.alpha_cap(race, skill);
        assert!((1..MAX_SKILL_LEVEL).contains(&cap), "the fixture skill must lapse partly on Alpha");
        let rank = skill_type(&s.client.sde, skill).rank;
        let points = sp_for_level(rank, i64::from(MAX_SKILL_LEVEL));
        let capped_points = sp_for_level(rank, i64::from(cap));
        let modifier = ty.effects().iter().filter_map(|e| s.client.sde.dogma.effect(e.effect_id))
            .flat_map(|e| e.modifiers()).find(|m| m.func == "ItemModifier" && m.domain == "shipID"
                && m.op == infinity_core::consts::dogma::operations::OP_POST_PERCENT)
            .expect("evasiveness passive percentage modifier");
        let (attribute, operation) = (modifier.modified, modifier.op);
        let per_level = ty.attribute(modifier.modifying).expect("SDE per-level evasiveness bonus");
        let hull = s.client.sde.types.iter().find(|t| t.published == Some(true)
            && t.category_id == Some(infinity_core::consts::CATEGORY_SHIP)
            && t.attribute(attribute).is_some_and(|v| v > 0.0)).unwrap().type_id;
        let ship = infinity_storage::dao::items::creation::rookie_ship(&s.client.db, hull,
            s.fixture.character, s.station, FLAG_HANGAR).await.unwrap();
        infinity_storage::dao::characters::selection::set_ship(&s.client.db, s.fixture.character, ship).await.unwrap();
        s.client.session.apply(vec![("shipid", Value::Int(ship))]);
        s.train(skill, MAX_SKILL_LEVEL).await;
        let original = learned::current(&s.client.db, s.fixture.character).await.unwrap();
        let default = infinity_storage::dao::accounts::subscriptions::by_user(&s.client.db, s.fixture.account).await.unwrap();
        assert_eq!((default.grade, default.omega_until, default.grace_until), (OMEGA, None, None));
        let mut expected = vec![];
        for (id, method, level, sp) in [
            ("omega", "GetSkills", MAX_SKILL_LEVEL, points),
            ("alpha", "GetSkills", cap, capped_points),
            ("raw", "GetAllSkills", MAX_SKILL_LEVEL, points),
            ("restored", "GetSkills", MAX_SKILL_LEVEL, points),
        ] {
            plan(&mut expected, id, s.fixture.character, "skillHandler", method, json!([]), skill_oracle(skill, level, sp, rank));
        }
        plan(&mut expected, "grade", s.fixture.character, "subscriptionMgr", "GetCloneGrade", json!([]), journal::scalar("int", json!(ALPHA)));
        expected.push(json!({"id":"alpha-brain","kind":"notification","stream":s.fixture.character.to_string(),
            "service":"OnServerBrainUpdated","expected":{"type":"brain","skill":skill,"attribute":attribute,
                "operation":operation,"value":per_level * f64::from(cap),"target":ship}}));
        let mut capture = journal::Capture::freeze(journal::ALPHA, "alpha-projection",
            "services::tests::alpha_clone::protocol::default_omega_alpha_caps_and_upgrade_preserve_trained_skills", expected);
        let omega = capture.call(&mut s.client, "omega", "skillHandler", "GetSkills", &[], None).await.unwrap();
        assert_eq!(skill_entry(&omega, skill), (MAX_SKILL_LEVEL, points, None));
        s.grade(ALPHA).await;
        let alpha = capture.call(&mut s.client, "alpha", "skillHandler", "GetSkills", &[], None).await.unwrap();
        assert_eq!(skill_entry(&alpha, skill), (cap, capped_points, None));
        let raw = capture.call(&mut s.client, "raw", "skillHandler", "GetAllSkills", &[], None).await.unwrap();
        assert_eq!(skill_entry(&raw, skill), (MAX_SKILL_LEVEL, points, None));
        assert_eq!(capture.call(&mut s.client, "grade", "subscriptionMgr", "GetCloneGrade", &[], None).await.unwrap(), Value::Int(i64::from(ALPHA)));
        let fit = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, ship).await.unwrap();
        assert_eq!(fit.dogma.value(Key::Skill(skill), ATTR_SKILL_LEVEL), f64::from(cap));
        // update() is the production emitter; retain its actual outgoing packet's
        // inner arguments, not compile()+a test-authored notification envelope.
        let before = s.client.outbox.len();
        crate::services::dogma::brain::update(&mut s.client).await.unwrap();
        let packet = &s.client.outbox[before];
        let infinity_wire::macho::Address::Broadcast { broadcast_id, .. } = &packet.destination else { panic!("brain broadcast") };
        assert_eq!(broadcast_id.as_text().as_deref(), Some("OnServerBrainUpdated"));
        let body = packet.body[0].items().unwrap();
        let envelope = marshal::loads(body[1].as_bytes().unwrap()).unwrap();
        let fields = envelope.items().unwrap();
        assert_eq!(fields[0].as_int(), Some(1));
        let args = fields[1].items().unwrap();
        capture.notification("alpha-brain", s.fixture.character, "OnServerBrainUpdated", args);
        let versioned = args[0].items().unwrap();
        let brain = marshal::loads(versioned[1].as_bytes().unwrap()).unwrap();
        let effects = brain.items().unwrap()[1].items().unwrap();
        assert!(has_skill_bonus(effects, skill, per_level * f64::from(cap)),
            "Alpha brain applies only capped passive bonus");
        s.grade(OMEGA).await;
        let restored = capture.call(&mut s.client, "restored", "skillHandler", "GetSkills", &[], None).await.unwrap();
        assert_eq!(skill_entry(&restored, skill), (MAX_SKILL_LEVEL, points, None));
        let restored_fit = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, ship).await.unwrap();
        assert_eq!(restored_fit.dogma.value(Key::Skill(skill), ATTR_SKILL_LEVEL), f64::from(MAX_SKILL_LEVEL));
        let restored_brain = crate::services::dogma::brain::bootstrap(&s.client).await.unwrap();
        assert!(has_skill_bonus(restored_brain.items().unwrap()[2].items().unwrap(), skill,
            per_level * f64::from(MAX_SKILL_LEVEL)), "Omega restores the full dormant passive bonus");
        assert!(learned::current(&s.client.db, s.fixture.character).await.unwrap() == original);
        capture.finish();
    }).await;
    s.close().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires dedicated initialized INFINITY_TEST_DATABASE_URL; optional ALPHA_CLONE_CAPTURE_DIR and SOURCE_RECEIPT"]
async fn alpha_queue_dispatch_success_paused_save_and_both_native_refusals() {
    let mut s = Scene::new().await;
    let mut beginner = Scene::new().await;
    let result = crate::tests::catch_scenario(async {
        let race = learned::race(&s.client.db, s.fixture.character).await.unwrap().unwrap();
        let candidates: Vec<_> = s.client.sde.types.iter().filter(|t| t.category_id == Some(CATEGORY_SKILL)
            && t.published == Some(true) && s.client.sde.skill_plans.requirements(t.type_id).is_empty()).collect();
        let allowed = candidates.iter().find(|t| s.client.sde.clone_grades.alpha_cap(race, t.type_id) >= 1).unwrap().type_id;
        let restricted = candidates.iter().find(|t| s.client.sde.clone_grades.alpha_cap(race, t.type_id) < MAX_SKILL_LEVEL
            && t.type_id != allowed).unwrap().type_id;
        let cap = s.client.sde.clone_grades.alpha_cap(race, restricted);
        s.train(allowed, 0).await;
        beginner.train(allowed, 0).await;
        beginner.grade(ALPHA).await;
        s.train(restricted, cap).await;
        let mut ballast = 0_i64;
        for ty in candidates.iter().filter(|t| t.type_id != allowed && t.type_id != restricted) {
            s.train(ty.type_id, MAX_SKILL_LEVEL).await;
            ballast += sp_for_level(skill_type(&s.client.sde, ty.type_id).rank, i64::from(MAX_SKILL_LEVEL));
            if ballast >= 5_000_000 { break; }
        }
        assert!(ballast >= 5_000_000, "real fully-trained skills supply the Alpha total-SP refusal");
        s.grade(ALPHA).await;
        let blocked = queue(restricted, cap + 1);
        let permitted = queue(allowed, 1);
        let args_json = |id, level, active| json!([{ "0": [id, level] }, active]);
        let mut expected = vec![];
        let refusal = |message| json!({"type":"error","message":message,"params":{"type":"dict","items":[]}});
        plan(&mut expected, "omega-required", s.fixture.character, "skillHandler", "SaveNewQueue",
            args_json(restricted, cap + 1, 1), refusal("SkillInQueueRequiresOmegaCloneState"));
        plan(&mut expected, "sp-limit", s.fixture.character, "skillHandler", "SaveNewQueue",
            args_json(allowed, 1, 1), refusal("SkillInQueueOverAlphaSpTrainingSize"));
        plan(&mut expected, "paused", s.fixture.character, "skillHandler", "SaveNewQueue",
            args_json(restricted, cap + 1, 0), json!({"type":"none"}));
        plan(&mut expected, "success", beginner.fixture.character, "skillHandler", "SaveNewQueue",
            args_json(allowed, 1, 1), json!({"type":"none"}));
        let mut capture = journal::Capture::freeze(journal::ALPHA, "alpha-queue",
            "services::tests::alpha_clone::protocol::alpha_queue_dispatch_success_paused_save_and_both_native_refusals", expected);
        let before = learned::current(&s.client.db, s.fixture.character).await.unwrap();
        error(capture.call(&mut s.client, "omega-required", "skillHandler", "SaveNewQueue", &[blocked.clone(), Value::Int(1)], None).await,
            "SkillInQueueRequiresOmegaCloneState");
        error(capture.call(&mut s.client, "sp-limit", "skillHandler", "SaveNewQueue", &[permitted, Value::Int(1)], None).await,
            "SkillInQueueOverAlphaSpTrainingSize");
        assert!(infinity_storage::dao::skills::queue::list(&s.client.db, s.fixture.character).await.unwrap().is_empty());
        capture.call(&mut s.client, "paused", "skillHandler", "SaveNewQueue", &[blocked, Value::Int(0)], None).await.unwrap();
        let paused = infinity_storage::dao::skills::queue::list(&s.client.db, s.fixture.character).await.unwrap();
        assert_eq!(paused.len(), 1);
        assert_eq!((paused[0].start_time, paused[0].end_time), (None, None));
        capture.call(&mut beginner.client, "success", "skillHandler", "SaveNewQueue",
            &[queue(allowed, 1), Value::Int(1)], None).await.unwrap();
        let active = infinity_storage::dao::skills::queue::list(&beginner.client.db, beginner.fixture.character).await.unwrap();
        assert_eq!(active.len(), 1);
        assert!(active[0].start_time.is_some() && active[0].end_time > active[0].start_time);
        assert!(learned::current(&s.client.db, s.fixture.character).await.unwrap() == before);
        capture.finish();
    }).await;
    s.close().await;
    beginner.close().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
