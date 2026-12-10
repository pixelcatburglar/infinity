//! One real-SDE completeness exercise for all ordinary admission cells.
//! Requires the deployment's native SDE, never a reduced synthetic substitute.
use super::*;
use std::collections::BTreeSet;
use infinity_config::lua::LuaConfig;
use mlua::Lua;
const POLICY:&[u8]=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/lua/content/abyssal/policy.lua"));
const DATA:&[u8]=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/lua/content/abyssal/data/definitions.json"));
#[tokio::test]
#[ignore="requires a dedicated database containing the real native SDE"]
async fn real_sde_105_cells_315_rooms() {
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=crate::sde::load(&db).await.expect("real native SDE is required");
    let c=compile::compile(&Lua::new(),POLICY,DATA,"abyssal-authored-1",&LuaConfig::default(),Some(&sde)).unwrap();
    assert_eq!((c.admission_cells,c.room_slots),(105,315));
    assert_eq!(c.definitions.families.len(),24);
    assert_eq!(c.definitions.layouts.len(),15);
    let selected:BTreeSet<_>=c.definitions.families.iter().flat_map(|f|f.leaders.iter().chain(&f.pool)).map(|n|n.type_id).chain(std::iter::once(c.definitions.child_type)).collect();
    println!("selected NPC closure ({}): {selected:?}",selected.len());
    let mut cells=0;
    let mut rooms=0;
    for mode in &c.definitions.modes {for tier in 0..7 {for weather in &c.definitions.environment.weather_ids {
        let plan=c.generate_run(mode.id,tier,*weather,42).unwrap();
        assert_eq!(plan.rooms.len(),3);
        assert_eq!(serde_json::to_value(&plan).unwrap(),serde_json::to_value(c.generate_run(mode.id,tier,*weather,42).unwrap()).unwrap());
        for room in &plan.rooms {
            assert_eq!(room.spent+room.remaining,room.budget);
            assert_eq!(room.npcs.iter().map(|n|n.cost).sum::<i64>(),room.spent);
            assert!(room.npcs.iter().any(|n|n.required));
            assert!(room.npcs.iter().filter(|n|!n.required).all(|n|n.controller_slot.is_some()&&n.cost==0));
            assert_eq!(room.objects.iter().filter(|o|o.kind==model::ObjectKind::Cache).count(),1);
            assert_eq!(room.objects.iter().filter(|o|o.kind==model::ObjectKind::Extraction).count(),2);
            assert!(room.objects.iter().flat_map(|o|&o.loot).all(|l|l.quantity>0&&sde.types.get(l.type_id).is_some()));
            geometry::validate_room(&c,room).unwrap();
            rooms+=1;
        }
        cells+=1;
    }}}
    assert_eq!((cells,rooms),(105,315));
    for tier in 0..7 {for family in &c.definitions.families {
        let budget=c.definitions.budgets[tier];
        if !generator::family_eligible(family,tier as i64,budget){continue;}
        let report=c.generate_spawn_report(tier as i64,family.id,5,42).unwrap();
        for spawn in &report.spawns {
            assert_eq!(spawn.spent_points+spawn.remaining_points,spawn.spawn_points);
            assert_eq!(spawn.npcs.iter().map(|n|n.total_cost).sum::<i64>(),spawn.spent_points);
            assert!(spawn.npcs.iter().all(|n|n.total_cost==n.quantity*n.cost));
        }
    }}
    let retained=compile::retained_data(&c).unwrap();
    let reopened=compile::compile(&Lua::new(),POLICY,&retained,&c.definitions.version,&LuaConfig::default(),None).unwrap();
    assert_eq!(retained,compile::retained_data(&reopened).unwrap());
    // Missing retained projections are not replaced with current source definitions.
    assert!(compile::compile(&Lua::new(),POLICY,DATA,&c.definitions.version,&LuaConfig::default(),None).is_err());
}
