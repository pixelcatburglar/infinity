//! Player boarding/fitting refusals, expert item consumption and Omega recovery.
//! Uses real station ownership, reachable inventory and root RPC admission;
//! no malformed state or CharacterInputs construction bypasses clone policy.
use super::*;
use infinity_core::consts::{CATEGORY_SHIP, FLAG_HI_SLOT_FIRST};
use infinity_core::consts::dogma::{ATTR_REQUIRED_SKILLS, ATTR_REQUIRED_SKILL_LEVELS, ATTR_SKILL_LEVEL};
use infinity_service::identity::Identity;
use infinity_storage::dao::items::{creation, loading::ItemQuery};
use crate::services::{effects::online, inventory::{access::Container, movement}};
use infinity_dogma::Key;

#[tokio::test]
#[ignore = "requires dedicated initialized INFINITY_TEST_DATABASE_URL with SDE"]
async fn alpha_expert_item_overrides_caps_and_omega_restores_boarding_and_fitting() {
    let mut s = Scene::new().await;
    let result = crate::tests::catch_scenario(async {
        let race = learned::race(&s.client.db, s.fixture.character).await.unwrap().unwrap();
        let named = |name: &str| s.client.sde.types.iter().find(|t| t.name.as_deref() == Some(name)
            && t.published == Some(true)).unwrap().type_id;
        let (old_type, target_type, module_type) = (named("Capsule"), named("Buzzard"), named("Improved Cloaking Device II"));
        assert_eq!(s.client.sde.types.get(target_type).unwrap().category_id, Some(CATEGORY_SHIP));
        let mut prerequisites = std::collections::BTreeMap::<i32, i32>::new();
        for ty in [target_type, module_type] {
            let ty = s.client.sde.types.get(ty).unwrap();
            let mut omega_only = false;
            for (&id_attr, level_attr) in ATTR_REQUIRED_SKILLS.iter().zip(ATTR_REQUIRED_SKILL_LEVELS) {
                let id = ty.attribute(id_attr).unwrap_or(0.0) as i32;
                let level = ty.attribute(level_attr).unwrap_or(0.0) as i32;
                if id <= 0 { continue; }
                omega_only |= level > s.client.sde.clone_grades.alpha_cap(race, id);
                prerequisites.entry(id).and_modify(|old| *old = (*old).max(level)).or_insert(level);
            }
            assert!(omega_only, "fixture asset really requires a level unavailable to Alpha");
        }
        for (&skill, &level) in &prerequisites { s.train(skill, level).await; }
        let old = creation::rookie_ship(&s.client.db, old_type, s.fixture.character, s.station, FLAG_HANGAR).await.unwrap();
        let target = creation::rookie_ship(&s.client.db, target_type, s.fixture.character, s.station, FLAG_HANGAR).await.unwrap();
        let module = creation::rookie_ship(&s.client.db, module_type, s.fixture.character, s.station, FLAG_HANGAR).await.unwrap();
        let fitted = creation::rookie_ship(&s.client.db, module_type, s.fixture.character, target, FLAG_HI_SLOT_FIRST).await.unwrap();
        infinity_storage::dao::characters::selection::set_ship(&s.client.db, s.fixture.character, old).await.unwrap();
        s.client.session.apply(vec![("shipid", Value::Int(old))]);
        s.client.world.register_pilot(s.fixture.character, s.client.notify_tx.clone());
        s.client.world.set_online_session(s.fixture.character, infinity_core::session::OnlineSession::from_session(&s.client.session));
        // Honor the real registration deadline; no test-clock API or extra test domain.
        let deadline = crate::space::session_change::ship_change_deadline(filetime_now());
        let remaining = std::time::Duration::from_millis(
            infinity_core::time::ms_from_filetime_ticks(deadline.saturating_sub(filetime_now())) as u64 + 1);
        tokio::time::sleep(remaining).await;
        let initial_skills = learned::current(&s.client.db, s.fixture.character).await.unwrap();
        let omega = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, target).await.unwrap();
        for (&id, &level) in &prerequisites { assert_eq!(omega.dogma.value(Key::Skill(id), ATTR_SKILL_LEVEL), f64::from(level)); }
        s.grade(ALPHA).await;
        error(s.call("ship", "Board", &[Value::Int(target), Value::Int(old)]).await,
            infinity_core::messages::MSG_FITTING_HAS_SKILL_PREREQUISITES);
        assert_eq!(s.client.session.int("shipid"), Some(old));
        assert_eq!(infinity_storage::dao::characters::selection::ship_id(&s.client.db, s.fixture.character).await.unwrap(), Some(old));
        let identity = Identity::from_session(&s.client.session);
        let refusal = movement::move_item(&identity, &s.client.db, &s.client.world, &s.client.sde, None,
            s.client.notify_tx.clone(), &Container::Item(target), module, Some(s.station), Some(FLAG_HI_SLOT_FIRST + 1), None).await;
        assert!(matches!(refusal, Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_FITTING_HAS_SKILL_PREREQUISITES));
        let unchanged = infinity_service::items::load_items(&s.client.db, &s.client.sde, ItemQuery::Id(module)).await.unwrap().pop().unwrap();
        assert_eq!((unchanged.location_id, unchanged.flag_id), (s.station, FLAG_HANGAR));
        let denied = online::set_online(&identity, &s.client.db, &s.client.world, &s.client.sde,
            s.client.notify_tx.clone(), s.fixture.account, target, fitted, true, |_| Ok(())).await;
        assert!(matches!(denied, Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_ONLINE_HAS_SKILL_PREREQUISITES));
        let expert = s.client.sde.expert_systems.iter().find_map(|definition| {
            if definition.retired || definition.hidden { return None; }
            definition.skills.iter().find(|&&(id, level)| level > s.client.sde.clone_grades.alpha_cap(race, id)
                && !prerequisites.contains_key(&id)).map(|&(id, level)| (definition.type_id, id, level))
        }).expect("installable expert with an above-Alpha virtual grant");
        let item = creation::rookie_ship(&s.client.db, expert.0, s.fixture.character, s.station, FLAG_HANGAR).await.unwrap();
        assert_eq!(s.call("expertSystemMgr", "ConsumeExpertSystem", &[Value::Int(item)]).await.unwrap(), Value::None);
        let skills = s.call("skillHandler", "GetSkills", &[]).await.unwrap();
        let Value::Dict(entries) = skills else { panic!("effective expert skills") };
        let entry = &entries.iter().find(|(id, _)| id.as_int() == Some(i64::from(expert.1))).unwrap().1;
        let Value::Reduce { data, .. } = entry else { panic!("expert CharacterSkillEntry") };
        assert_eq!(data.items().unwrap()[1].items().unwrap()[4].as_int(), Some(i64::from(expert.2)));
        let granted = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, target).await.unwrap();
        assert_eq!(granted.dogma.value(Key::Skill(expert.1), ATTR_SKILL_LEVEL), f64::from(expert.2));
        assert!(learned::current(&s.client.db, s.fixture.character).await.unwrap() == initial_skills);
        s.call("expertSystemMgr", "RemoveMyExpertSystem", &[Value::Int(i64::from(expert.0))]).await.unwrap();
        let without = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, target).await.unwrap();
        assert_eq!(without.dogma.value(Key::Skill(expert.1), ATTR_SKILL_LEVEL), 0.0);
        s.grade(OMEGA).await;
        s.call("ship", "Board", &[Value::Int(target), Value::Int(old)]).await.unwrap();
        assert_eq!(s.client.session.int("shipid"), Some(target));
        let identity = Identity::from_session(&s.client.session);
        assert_eq!(movement::move_item(&identity, &s.client.db, &s.client.world, &s.client.sde, None,
            s.client.notify_tx.clone(), &Container::Item(target), module, Some(s.station), Some(FLAG_HI_SLOT_FIRST + 1), None).await.unwrap(), Some(module));
        online::set_online(&identity, &s.client.db, &s.client.world, &s.client.sde,
            s.client.notify_tx.clone(), s.fixture.account, target, fitted, true, |_| Ok(())).await.unwrap();
        let restored = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, target).await.unwrap();
        assert_eq!(restored.dogma.module_state(fitted).map(|state| state.0), Some(true));
        for (&id, &level) in &prerequisites { assert_eq!(restored.dogma.value(Key::Skill(id), ATTR_SKILL_LEVEL), f64::from(level)); }
        assert!(learned::current(&s.client.db, s.fixture.character).await.unwrap() == initial_skills);
        // Downgrading reconciles an already-online Omega-dependent module.
        s.grade(ALPHA).await;
        let downgraded = Fit::load(&s.client.db, s.client.sde.clone(), s.fixture.character, target).await.unwrap();
        assert_eq!(downgraded.dogma.module_state(fitted).map(|state| state.0), Some(false));
        assert!(learned::current(&s.client.db, s.fixture.character).await.unwrap() == initial_skills);
    }).await;
    s.close().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
