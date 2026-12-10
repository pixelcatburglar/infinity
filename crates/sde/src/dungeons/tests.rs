use super::*;

#[test]
fn archetype_titles_enrich_catalog_without_changing_generation_rows() {
    let rows = vec![
        Dungeon { id: 1, name_id: Some(10), has_name: true, difficulty: Some(1),
            faction_id: Some(20), archetype: Some(30), gated: true },
        Dungeon { id: 2, name_id: None, has_name: false, difficulty: None,
            faction_id: None, archetype: Some(31), gated: false },
        Dungeon { id: 3, name_id: Some(11), has_name: true, difficulty: None,
            faction_id: None, archetype: None, gated: false },
    ];
    let dungeons = Dungeons::from_rows(rows);
    assert_eq!(dungeons.archetype_title(30), None);
    let dungeons = dungeons.with_archetype_titles([(30, Some(40)), (31, None)]);

    assert_eq!(dungeons.archetype_title(30), Some(40));
    assert_eq!(dungeons.archetype_title(31), None);
    assert_eq!(dungeons.archetype_title(32), None);
    assert_eq!(dungeons.iter().map(|row| row.id).collect::<Vec<_>>(), vec![1, 2, 3]);
    let named = dungeons.get(1).unwrap();
    assert_eq!((named.name_id, named.faction_id, named.archetype), (Some(10), Some(20), Some(30)));
    assert_eq!(named.difficulty, Some(1));
    assert!(named.has_name && named.gated);
    let unnamed = dungeons.get(2).unwrap();
    assert!(!unnamed.has_name && !unnamed.gated);
    assert_eq!(unnamed.name_id, None);
    assert_eq!(unnamed.archetype, Some(31));
    assert_eq!(dungeons.get(3).unwrap().archetype, None);
}
