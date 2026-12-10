use super::*;
use infinity_sde::dungeons::Dungeon;

fn dungeon(id: i64, archetype: i64, name_id: Option<i64>, has_name: bool) -> Dungeon {
    Dungeon { id, name_id, has_name, difficulty: None, faction_id: Some(7), archetype: Some(archetype), gated: false }
}

#[test]
fn combat_preserves_null_name_and_sleeper_prefix_rules() {
    let d = dungeon(1, 24, None, true);
    assert!(combat_candidate(&d, None, 7, (1, 1), false, false));
    assert!(!combat_candidate(&d, None, 7, (1, 1), false, true));
    assert!(combat_candidate(&d, Some("Unsecured Frontier Stronghold"), 7, (1, 1), false, true));
    assert!(!combat_candidate(&d, Some("Other Frontier"), 7, (1, 1), false, true));
    assert!(!combat_candidate(&d, Some("Frontier"), 7, (2, 3), false, true));
}

#[test]
fn mining_name_matches_sql_patterns() {
    assert!(mining_name("Ancient Deposit", "Deposit", false));
    assert!(!mining_name("OLD Deposit", "Deposit", false));
    assert!(mining_name("Azure Nebula", " Nebula", true));
    assert!(!mining_name("Azure Nebula II", " Nebula", true));
}

#[test]
fn hacking_prefers_archetype_before_random_and_only_then_falls_back() {
    let rows = [dungeon(1, 24, Some(1), true), dungeon(2, 45, Some(2), true), dungeon(3, 45, None, true), dungeon(4, 45, None, false)];
    let names = |id| match id { 1 => Some("Local Site"), 2 => Some("Local Data"), _ => None };
    let ids = |v: Vec<&Dungeon>| v.into_iter().map(|d| d.id).collect::<Vec<_>>();
    assert_eq!(ids(hack_candidates(rows.iter(), names, 7, 45, "Local")), vec![2]);
    assert_eq!(ids(hack_candidates(rows.iter(), names, 7, 44, "Local")), vec![1, 2]);
    assert_eq!(ids(hack_candidates(rows.iter(), names, 7, 45, "Missing")), vec![2, 3]);
    assert!(!hack_name("Local Site: Annex", "Local"));
    assert!(!hack_name("Locally Site", "Local"));
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and loaded SDE"]
async fn far_targets_reserve_persisted_and_batch_allocations() {
    let mut config = crate::tests::database::test_database();
    config.schema_on_start = false;
    let db = Db::connect(&config).await.expect("database pool");
    let sde = crate::sde::load(&db).await.expect("loaded SDE");
    let _guard = load_lock().lock().await;
    let system = *sde.dungeons.systems_of_class(7).first().expect("known-space system");
    let mut here_targets = HashSet::new();
    let mut destinations = HashMap::new();
    let mut allocated: HashMap<i64, HashSet<String>> = HashMap::new();
    for _ in 0..64 {
        let (_, far) = match wormhole_pair(&db, &sde, system, 7, &[1, 2, 3, 4, 5, 6], &mut here_targets, &mut destinations).await {
            Ok(Some(pair)) => pair,
            _ => panic!("wormhole destination required"),
        };
        let persisted = infinity_storage::dao::exploration::sites(&db, far.system).await.unwrap();
        let reserved = destinations.get(&far.system).expect("destination reservation");
        assert!(reserved.contains(&far.target));
        for site in persisted {
            assert_ne!(site.target, far.target);
            assert!(reserved.contains(&site.target));
        }
        assert!(allocated.entry(far.system).or_default().insert(far.target));
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn retired_site_ids_are_not_reissued_after_reconnect() {
    crate::tests::init_config();
    let mut config = crate::tests::database::test_database();
    let db = Db::connect(&config).await.unwrap();
    let sde = crate::sde::load(&db).await.unwrap();
    let system = *sde.dungeons.systems_of_class(7).first().expect("real known-space system");
    let ids = infinity_storage::dao::exploration::reserve_site_ids(&db, 2).await.unwrap();
    assert_ne!(ids[0], ids[1], "each reserved value is a distinct identity");
    let site = new_site(ids[1], system, [AU, 0.0, 0.0], Kind::Anomaly, STRENGTH_ALL, 1.0, &mut HashSet::new());
    let result = crate::tests::catch_scenario(async {
        save_site(&db, &site).await.unwrap();
        assert!(infinity_storage::dao::exploration::sites(&db, system).await.unwrap().iter().any(|row| row.id == site.id));
        delete_site(&db, site.id).await.unwrap();
        assert!(!infinity_storage::dao::exploration::sites(&db, system).await.unwrap().iter().any(|row| row.id == site.id));
    }).await;
    delete_site(&db, site.id).await.unwrap();
    result.unwrap();
    drop(db);
    config.schema_on_start = false;
    let reopened = Db::connect(&config).await.unwrap();
    let next = infinity_storage::dao::exploration::next_site_id(&reopened).await.unwrap();
    let batch = infinity_storage::dao::exploration::reserve_site_ids(&reopened, 2).await.unwrap();
    assert!(next > *ids.iter().max().unwrap(), "retiring live rows cannot lower durable allocation");
    assert!(batch.iter().all(|id| *id > next), "batch and single allocation share the same durable sequence");
    assert_ne!(batch[0], batch[1]);
}
