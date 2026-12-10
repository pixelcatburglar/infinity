//! Threshold boundaries and loaded-SDE fleet authority for faction police.
use super::*;

#[test]
fn security_standing_and_capsule_boundaries() {
    for (character, minimum) in THRESHOLDS {
        assert!(wanted(minimum, character, 0.0, None));
        assert!(wanted(minimum - 0.049, character, 0.0, None));
        assert!(!wanted(minimum - 0.051, character, 0.0, None));
        assert!(!wanted(minimum, character, 0.0, Some(GROUP_CAPSULE)));
    }
    assert!(!wanted(1.0, -1.99, 0.0, None));
    assert!(!wanted(0.4, -10.0, -10.0, None));
    assert!(!wanted(0.449, -10.0, -10.0, None));
    assert!(wanted(0.45, -4.5, 0.0, None));
    assert!(wanted(0.45, 0.0, -5.0, None));
    assert!(!wanted(1.0, 0.0, -4.99, None));
    assert!(!wanted(1.0, -10.0, -10.0, Some(GROUP_CAPSULE)));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn all_eight_factions_use_real_police_hulls_and_corporations() {
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let corporations = [1000035, 1000051, 1000084, 1000120, 1000137, 1000123, 1000156, 1000148];
    for ((faction, types), corporation) in FLEETS.into_iter().zip(corporations) {
        assert_eq!(sde.factions.get(faction).unwrap().corporation_id, Some(corporation));
        for id in types {
            assert_eq!(sde.types.get(*id).expect("police hull in SDE").group_id, Some(GROUP_POLICE));
        }
        let (owner, fleet) = fleet(&sde, faction).expect("combat-capable police fleet");
        assert_eq!(owner, corporation);
        assert!(!fleet.is_empty());
        assert!(fleet.iter().all(|kind| types.contains(&kind.type_id)));
    }
    assert!(fleet(&sde, 500005).is_none(), "an unmapped faction cannot invent officers");
}
