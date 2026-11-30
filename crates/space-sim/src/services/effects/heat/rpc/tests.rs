use super::*;

#[test]
fn strict_overload_arguments() {
    assert_eq!(arguments(&[Value::Int(10), Value::Int(3001)], false), Some((10, Some(3001))));
    assert_eq!(arguments(&[Value::Int(10)], true), Some((10, None)));
    for args in [vec![], vec![Value::Int(0)], vec![Value::Float(10.0)], vec![Value::Bool(true)], vec![Value::Int(10), Value::Int(1)]] {
        assert_eq!(arguments(&args, true), None);
    }
    for args in [vec![Value::Int(10)], vec![Value::Int(-1), Value::Int(1)], vec![Value::Int(10), Value::Float(1.0)], vec![Value::Int(10), Value::Int(i64::MAX)]] {
        assert_eq!(arguments(&args, false), None);
    }
}


#[test]
fn single_and_rack_return_shapes() {
    let modules = vec![(Module { id: 10, type_id: 20, flag: 11 }, 3001), (Module { id: 12, type_id: 20, flag: 12 }, 3001)];
    assert_eq!(result_value(false, &modules), Value::None);
    assert_eq!(result_value(true, &modules), Value::list([Value::Int(10), Value::Int(12)]));
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn sde_types_have_at_most_one_overload_effect() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::sde::load(&db).await.unwrap();
    for ty in sde.types.iter() {
        assert!(ty.effects().iter().filter(|effect| sde.dogma.effect(effect.effect_id)
            .is_some_and(|row| row.effect_category == Some(OVERLOAD_CATEGORY))).count() <= 1, "type {}", ty.type_id);
    }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn rack_selection_expands_bank_and_checks_skipped_member_skill() {
    use crate::services::effects::tests::fixture;
    use crate::services::tests::fixture::ShipItemSpec;
    use infinity_core::consts::{CATEGORY_MODULE, FLAG_HI_SLOT_FIRST, GROUPABLE_GROUP_IDS, dogma::ATTR_HI_SLOTS};

    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (gun, activation) = sde.types.iter()
        .filter(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MODULE)
            && ty.group_id.is_some_and(|group| GROUPABLE_GROUP_IDS.contains(&i64::from(group)))
            && ty.effects().iter().any(|row| sde.dogma.effect(row.effect_id)
                .is_some_and(|effect| effect.effect_category == Some(OVERLOAD_CATEGORY))))
        .find_map(|ty| ty.effects().iter().find_map(|row| {
            let effect = registry::resolve(&sde, row.effect_id)?;
            (matches!(effect.kind, crate::services::effects::EffectKind::Turret)
                && effect.attribute(registry::EffectAttribute::Duration).is_some())
                .then_some((ty.type_id, row.effect_id))
        })).expect("groupable overloadable turret");
    let attrs = [(REQUIRED_THERMODYNAMICS, 0.0), (ATTR_STRUCTURE_HP, 100.0), (ATTR_HULL_DAMAGE, 0.0)];
    let untrained = [(REQUIRED_THERMODYNAMICS, 6.0)];
    let extra = [
        ShipItemSpec { type_id: gun, flag_id: FLAG_HI_SLOT_FIRST + 1, quantity: 1, singleton: true, online: true, attributes: &attrs },
        ShipItemSpec { type_id: gun, flag_id: FLAG_HI_SLOT_FIRST + 2, quantity: 1, singleton: true, online: true, attributes: &untrained },
        ShipItemSpec { type_id: gun, flag_id: FLAG_HI_SLOT_FIRST + 3, quantity: 1, singleton: true, online: false, attributes: &attrs },
    ];
    let mut space = fixture::in_space(&db, &sde, gun, activation, &attrs, &extra, None, None).await;
    let result = crate::tests::catch_scenario(async {
        let (ship, master, slave) = (space.fixture.ship, space.module, space.fixture.items[1]);
        fixture::gm_value(&mut space.client, ship, ATTR_HI_SLOTS, 4.0).await;
        fixture::gm_value(&mut space.client, ship, super::super::CAPACITY[2], 100.0).await;
        fixture::dogma_call(&mut space.client, "LinkWeapons", &[Value::Int(ship), Value::Int(master), Value::Int(slave)])
            .await.expect("link real weapon bank");
        let selected = fixture::dogma_call(&mut space.client, "OverloadRack", &[Value::Int(slave)])
            .await.expect("overload rack by slave");
        let mut expected = vec![master, slave];
        expected.sort_unstable();
        assert_eq!(selected, Value::list(expected.iter().copied().map(Value::Int)));
        let primed = super::super::overloaded_modules();
        assert!(expected.iter().all(|module| primed.contains(module)));
        assert!(space.fixture.items[2..].iter().all(|module| !primed.contains(module)),
            "untrained and offline standalone modules must not be selected");
        fixture::dogma_call(&mut space.client, "StopOverloadRack", &[Value::Int(master)])
            .await.expect("stop idle rack");

        // A candidate skipped for missing skills is still mandatory when its bank expands.
        fixture::gm_value(&mut space.client, slave, REQUIRED_THERMODYNAMICS, 6.0).await;
        let refusal = fixture::dogma_call(&mut space.client, "OverloadRack", &[Value::Int(master)]).await;
        assert!(matches!(refusal, Err(CallError::User { msg, dict })
            if msg == messages::MSG_CUSTOM_NOTIFY && dict.iter().any(|(key, value)|
                key == "notify" && *value == Value::unicode(messages::heat::THERMODYNAMICS_REQUIRED))));
        let primed = super::super::overloaded_modules();
        assert!(space.fixture.items.iter().all(|module| !primed.contains(module)),
            "a refused rack must not partially prime its valid members");
    }).await;
    fixture::teardown(&db, space).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
