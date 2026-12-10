//! Pure unnamed-dungeon policy and real-SDE browsing through the production root dispatch.
use super::*;
use super::capture::{Capture, Step};
use crate::services::tests::{client, fixture};

#[test]
fn catalogue_excludes_and_rejects_unnamed_dungeons() {
    use infinity_sde::dungeons::{Dungeon, Dungeons};

    let dungeons = Dungeons::from_rows(vec![
        Dungeon { id: 1, name_id: Some(10), has_name: true, difficulty: None,
            faction_id: None, archetype: None, gated: false },
        Dungeon { id: 2, name_id: None, has_name: false, difficulty: None,
            faction_id: None, archetype: None, gated: false },
    ]);
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service: "dungeon", method: "DEGetDungeons",
        args: &[], kwargs: &kwargs, bound: false, bind_params: None };
    assert_eq!(catalogue(&dungeons, &call).unwrap(), Value::List(vec![keyval([
        ("dungeonID", Value::Int(1)),
        ("dungeonNameID", Value::Int(10)),
        ("factionID", Value::None),
    ])]));

    let kwargs = Value::dict([("dungeonID", Value::Int(2))]);
    let call = Call { kwargs: &kwargs, ..call };
    match catalogue(&dungeons, &call) {
        Err(CallError::User { msg, dict }) => {
            assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
            assert_eq!(dict, vec![("notify".to_owned(), Value::unicode(text::DUNGEON_NOT_BROWSABLE))]);
        }
        result => panic!("expected unnamed dungeon refusal, got {result:?}"),
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn catalog_root_dispatch_capture() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut client, _peer) = client(test_db, owner.character).await;
        client.login.user_id = owner.account;
        let sde = &client.sde;
        let mut named: Vec<_> = sde.dungeons.iter().filter(|row| row.name_id.is_some()).collect();
        named.sort_unstable_by_key(|row| row.id);
        assert!(!named.is_empty(), "real named dungeon catalogue required");
        let selected = named.iter().copied().find(|row| row.archetype.is_some()
            && row.faction_id.is_some_and(|id| sde.factions.get(id).is_some())).expect("real archetype/faction intersection required");
        let archetype = selected.archetype.unwrap();
        let faction = selected.faction_id.unwrap();
        let missing = sde.dungeons.iter().map(|row| row.id).max().unwrap().checked_add(1).unwrap();
        let unnamed = sde.dungeons.iter().find(|row| row.name_id.is_none()).map(|row| row.id);
        let mismatch = if archetype == 0 { 1 } else { 0 };
        // Independent SDE oracle, complete before any RPC. Do not call production
        // catalogue/filter/selection builders to determine the expected results.
        let rows = |id: Option<i64>, arch: Option<i64>, fac: Option<i64>| Value::List(named.iter().filter(|row| {
            id.is_none_or(|value| row.id == value) && arch.is_none_or(|value| row.archetype == Some(value))
                && fac.is_none_or(|value| row.faction_id == Some(value))
        }).map(|row| keyval([
            ("dungeonID", Value::Int(row.id)),
            ("dungeonNameID", Value::Int(row.name_id.unwrap())),
            ("factionID", row.faction_id.map_or(Value::None, Value::Int)),
        ])).collect());
        let arches: BTreeSet<_> = named.iter().filter_map(|row| row.archetype).collect();
        let expected_archetypes = Value::List(arches.into_iter().map(|id| {
            let label = sde.dungeons.archetype_title(id).and_then(|title| sde.localization.chinese(title))
                .map(str::to_owned).unwrap_or_else(|| infinity_core::messages::exploration::archetype_label(id));
            Value::Tuple(vec![Value::unicode(label), Value::Int(id)])
        }).collect());
        let faction_ids: BTreeSet<_> = named.iter().filter_map(|row| row.faction_id)
            .filter(|id| sde.factions.get(*id).is_some()).collect();
        let expected_factions = Value::List(faction_ids.into_iter().map(Value::Int).collect());
        let refusal = Value::tuple([Value::str(infinity_core::messages::MSG_CUSTOM_NOTIFY), Value::dict([
            ("notify", Value::unicode(infinity_core::messages::exploration::DUNGEON_NOT_BROWSABLE)),
        ])]);
        let step = |id, method, kwargs, expected, error, coverage| Step {
            id, service: "dungeon", method, args: vec![], kwargs, expected, error, coverage,
        };
        let mut steps = vec![
            step("catalog", "DEGetDungeons", Value::Dict(vec![]), rows(None,None,None), false, vec!["catalog"]),
            step("none", "DEGetDungeons", Value::dict([("dungeonID",Value::None),("archetypeID",Value::None),("factionID",Value::None)]), rows(None,None,None), false, vec!["none"]),
            step("archetype", "DEGetDungeons", Value::dict([("archetypeID",Value::Int(archetype))]), rows(None,Some(archetype),None), false, vec!["single"]),
            step("faction", "DEGetDungeons", Value::dict([("factionID",Value::Int(faction))]), rows(None,None,Some(faction)), false, vec!["single"]),
            step("intersection", "DEGetDungeons", Value::dict([("archetypeID",Value::Int(archetype)),("factionID",Value::Int(faction))]), rows(None,Some(archetype),Some(faction)), false, vec!["intersection"]),
            step("detail", "DEGetDungeons", Value::dict([("dungeonID",Value::Int(selected.id))]), rows(Some(selected.id),None,None), false, vec!["detail"]),
            step("detail-intersection", "DEGetDungeons", Value::dict([("dungeonID",Value::Int(selected.id)),("archetypeID",Value::Int(archetype)),("factionID",Value::Int(faction))]), rows(Some(selected.id),Some(archetype),Some(faction)), false, vec!["intersection","detail"]),
            step("archetypes", "DEGetArchetypes", Value::Dict(vec![]), expected_archetypes, false, vec!["archetypes"]),
            step("factions", "DEGetFactions", Value::Dict(vec![]), expected_factions, false, vec!["factions"]),
            step("missing", "DEGetDungeons", Value::dict([("dungeonID",Value::Int(missing))]), refusal.clone(), true, vec!["reject-missing"]),
            step("mismatch", "DEGetDungeons", Value::dict([("dungeonID",Value::Int(selected.id)),("archetypeID",Value::Int(mismatch))]), refusal.clone(), true, vec!["reject-mismatch"]),
            step("zero", "DEGetDungeons", Value::dict([("archetypeID",Value::Int(0))]), rows(None,Some(0),None), false, vec!["zero"]),
        ];
        if let Some(unnamed) = unnamed {
            steps.push(step("unnamed", "DEGetDungeons", Value::dict([("dungeonID",Value::Int(unnamed))]), refusal, true, vec!["reject-unnamed"]));
        }
        let capture = Capture::freeze("catalog", &client, &steps);
        capture.run(&mut client, &steps).await;
    }).await;
    fixture::cleanup(&db, owner).await.unwrap();
    result.unwrap();
}
