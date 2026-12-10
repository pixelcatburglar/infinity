use super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn pickup_slices_loaded_settlement_and_notify_commit() {
    let mut f = space().await;
    let owner = f.fixture.character;
    let (module_type, charge_type) = crate::services::combat::targeting_charges::tests::compatible_ammunition(&f.sde);
    let attr = |name: &str| f.sde.dogma.attributes_by_name(name).next().map(|a| a.attribute_id);
    let named = |names: &[String]| names.iter().map(|name| attr(name).expect("required dogma attribute")).collect::<Vec<_>>();
    let groups = named(&(1..=20).map(|i| format!("canFitShipGroup{i:02}")).collect::<Vec<_>>());
    let types = named(&(1..=12).map(|i| format!("canFitShipType{i}")).collect::<Vec<_>>());
    let (max_group, max_type) = (attr("maxGroupFitted").expect("required dogma attribute"), attr("maxTypeFitted").expect("required dogma attribute"));
    let unrestricted = |t: &infinity_sde::types::TypeData| groups.iter().chain(types.iter()).all(|a| t.attribute(*a).unwrap_or(0.0) == 0.0)
        && t.attribute(max_group).unwrap_or(0.0) == 0.0 && t.attribute(max_type).unwrap_or(0.0) == 0.0;
    let autofit_type = f.sde.types.iter().find(|t| t.published == Some(true) && t.category_id == Some(infinity_core::consts::CATEGORY_MODULE)
        && matches!(crate::services::effects::fitting::rack(&f.sde.types, t.type_id), Some((effect, _, _))
            if effect == infinity_core::consts::dogma::EFFECT_LO_POWER || effect == infinity_core::consts::dogma::EFFECT_MED_POWER || effect == infinity_core::consts::dogma::EFFECT_HI_POWER)
        && !t.effects().iter().any(|e| e.effect_id == infinity_core::consts::dogma::EFFECT_TURRET_FITTED || e.effect_id == infinity_core::consts::dogma::EFFECT_LAUNCHER_FITTED)
        && unrestricted(t)).expect("published ordinary module").type_id;
    let rack_attr = crate::services::effects::fitting::rack(&f.sde.types, module_type).map(|(_, attr, _)| attr)
        .into_iter().chain(crate::services::effects::fitting::rack(&f.sde.types, autofit_type).map(|(_, attr, _)| attr));
    let mut required = std::collections::BTreeMap::new();
    for kind in [module_type, autofit_type] {
        for (&skill, level) in infinity_core::consts::dogma::ATTR_REQUIRED_SKILLS.iter().zip(infinity_core::consts::dogma::ATTR_REQUIRED_SKILL_LEVELS) {
            let Some(skill) = f.sde.types.get(kind).and_then(|t| t.attribute(skill)).filter(|v| *v > 0.0) else { continue };
            let level = f.sde.types.get(kind).and_then(|t| t.attribute(level)).unwrap_or(0.0) as i32;
            required.entry(skill as i32).and_modify(|old: &mut i32| *old = (*old).max(level)).or_insert(level);
        }
    }
    let (root, loot_ids) = spawn(&f, owner, [50.0, 0.0, 0.0], vec![(f.loot_type, 7), (f.loot_type, 3)]).await;
    let (rest, rest_ids) = spawn(&f, owner, [60.0, 0.0, 0.0], vec![(f.loot_type, 9), (f.loot_type, 4)]).await;
    let scenario = crate::tests::catch_scenario(async {
        // A second in-range pilot registers for source notifications.
        let other = fixture::create(&f.db).await.unwrap();
        let other_ship = infinity_storage::dao::items::creation::positioned(&f.db, f.ship_type, other.character, f.system, [100.0, 0.0, 0.0]).await.unwrap();
        f.world.add_ship(f.system, ball(other_ship, f.ship_type, other.character, Some(other.character), [100.0, 0.0, 0.0])).await.unwrap();
        let (notice_tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        f.world.register_pilot(other.character, notice_tx);
        let module = infinity_storage::dao::items::transfers::insert(&f.db, module_type, owner, f.ship, infinity_core::consts::FLAG_FITTING_FIRST, 1).await.unwrap();
        f.db.execute("UPDATE game.items SET singleton=true WHERE item_id=$1", &[&module]).await.unwrap();
        infinity_storage::dao::items::dogma::set_override(&f.db, module, infinity_core::consts::dogma::ATTR_CAPACITY, f.sde.types.get(charge_type).unwrap().volume.unwrap() * 5.0).await.unwrap();
        assert!(infinity_storage::dao::items::combat::apply_loads(&f.db, f.ship, &[(0, 27, charge_type, 5, 0, None)]).await.unwrap());
        crate::services::skills::gm::apply(&mut f.client, owner, infinity_social::skills::gm::Change::Set(required.into_iter().collect())).await.unwrap();
        for attr in rack_attr { infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, attr, f64::from(crate::services::effects::fitting::RACK_WIDTH)).await.unwrap(); }
        infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, infinity_core::consts::dogma::ATTR_CPU_OUTPUT, 1e9).await.unwrap();
        infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, infinity_core::consts::dogma::ATTR_POWER_OUTPUT, 1e9).await.unwrap();
        let fit = crate::services::fit::Fit::load(&f.db, f.sde.clone(), owner, f.ship).await.unwrap();
        let condition = crate::services::combat::prepare_condition_with_fit(&f.db, f.ship, &fit.dogma).await.unwrap();
        f.world.with(f.system, move |s| s.install_condition(f.ship, condition.into_condition(), fit)).await.unwrap();
        let (ship, module_id) = (f.ship, module);
        let membership = f.world.with(f.system, move |s| s.combat_membership_generation(ship)).await.unwrap().unwrap();
        f.world.with(f.system, move |s| {
            s.publish_loaded_absolute(ship, membership, vec![
                crate::space::combat::loaded::LoadedSeed { module: module_id, flag: 27, type_id: Some(charge_type), quantity: 5, pending: false, binding_owner: None }]);
            let permit = s.hold_loaded_use(ship, module_id).unwrap();
            assert_eq!(s.consume_loaded(permit), Some((charge_type, 4)));
        }).await.unwrap();
        // Whole take of the first stack through the real bound RPC.
        let none = Value::Dict(vec![]);
        let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(f.ship)]).await;
        let moved = call(&mut f.client, "Add", &params, &[Value::Int(loot_ids[0]), Value::Int(root)], &none).await.unwrap().as_int().unwrap();
        assert_eq!(moved, loot_ids[0]);
        let row = f.db.query_one("SELECT owner_id, location_id, flag_id, quantity FROM game.items WHERE item_id=$1", &[&loot_ids[0]]).await.unwrap();
        assert_eq!((row.get::<_, i64>("owner_id"), row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id"), row.get::<_, i64>("quantity")),
            (owner, f.ship, FLAG_CARGO, 7));
        assert_eq!(view(&f, root).await.unwrap(), vec![(loot_ids[1], 3, owner, 0)]);
        // The dirty loaded row settled with its real charge type and quantity.
        let loaded = f.db.query_one("SELECT type_id, quantity FROM game.module_charges WHERE ship_id=$1 AND flag_id=$2",
            &[&f.ship, &27]).await.unwrap();
        assert_eq!((loaded.get::<_, i32>("type_id"), loaded.get::<_, i64>("quantity")), (charge_type, 4));
        // Partial take: a fresh reserved slice id carries only the taken quantity.
        let split = call(&mut f.client, "Add", &params, &[Value::Int(loot_ids[1]), Value::Int(root)], &Value::dict([("qty", Value::Int(2))])).await.unwrap().as_int().unwrap();
        assert_ne!(split, loot_ids[1]);
        let row = f.db.query_one("SELECT location_id, flag_id, quantity FROM game.items WHERE item_id=$1", &[&split]).await.unwrap();
        assert_eq!((row.get::<_, i64>("location_id"), row.get::<_, i32>("flag_id"), row.get::<_, i64>("quantity")), (f.ship, FLAG_CARGO, 2));
        assert_eq!(view(&f, root).await.unwrap(), vec![(loot_ids[1], 1, owner, 0)]);
        // MultiAdd moves the two stacks of the other root, one commit each.
        call(&mut f.client, "MultiAdd", &params, &[Value::list([Value::Int(rest_ids[0]), Value::Int(rest_ids[1])]), Value::Int(rest)], &none).await.unwrap();
        for id in rest_ids {
            let row = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&id]).await.unwrap();
            assert_eq!(row.get::<_, i64>("location_id"), f.ship);
        }
        // A full-cargo refusal changes nothing in the source.
        infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, infinity_core::consts::dogma::ATTR_CAPACITY, 0.0).await.unwrap();
        assert!(call(&mut f.client, "Add", &params, &[Value::Int(loot_ids[1]), Value::Int(root)], &none).await.is_err());
        assert_eq!(view(&f, root).await.unwrap(), vec![(loot_ids[1], 1, owner, 0)]);
        // R1: a persistent item can never be deposited into a transient root.
        let kept = infinity_storage::dao::items::transfers::insert(&f.db, f.loot_type, owner, f.ship, FLAG_CARGO, 1).await.unwrap();
        let wparams = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(root)]).await;
        assert!(call(&mut f.client, "Add", &wparams, &[Value::Int(kept), Value::Int(f.ship)], &none).await.is_err());
        let row = f.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&kept]).await.unwrap();
        assert_eq!(row.get::<_, i64>("location_id"), f.ship);
        // Emptying the wreck flips its isEmpty slim through the ordered channel.
        infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, infinity_core::consts::dogma::ATTR_CAPACITY, 1e9).await.unwrap();
        call(&mut f.client, "Add", &params, &[Value::Int(loot_ids[1]), Value::Int(root)], &none).await.unwrap();
        assert!(view(&f, root).await.unwrap().is_empty());
        // The slim update is queued for the next destiny boundary, so the ball
        // is observed through the actor until that ordered projection lands.
        tokio::time::timeout(WAIT, async {
            loop {
                let projected = f.world.ball(f.system, root).await
                    .expect("the wreck actor left before its empty projection")
                    .slim.iter().any(|(k, v)| *k == "isEmpty" && *v == Value::Bool(true));
                if projected { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("ordered isEmpty projection never appeared");
        assert!(f.world.ball(f.system, root).await.unwrap().slim.iter().any(|(k, v)| *k == "isEmpty" && *v == Value::Bool(true)));
        // flag=0 on a module is a real autofit: it takes exactly 1 into a free slot.
        let (last, last_ids) = spawn(&f, owner, [70.0, 0.0, 0.0], vec![(autofit_type, 2)]).await;
        let fitted = call(&mut f.client, "Add", &params, &[Value::Int(last_ids[0]), Value::Int(last)], &Value::dict([("flag", Value::Int(0))])).await.unwrap().as_int().unwrap();
        let row = f.db.query_one("SELECT location_id, flag_id, quantity FROM game.items WHERE item_id=$1", &[&fitted]).await.unwrap();
        assert_eq!(row.get::<_, i64>("location_id"), f.ship);
        assert!((FLAG_FITTING_FIRST..=infinity_core::consts::FLAG_FITTING_LAST).contains(&row.get::<_, i32>("flag_id")) && row.get::<_, i64>("quantity") == 1);
        assert_eq!(view(&f, last).await.unwrap(), vec![(last_ids[0], 1, owner, 0)]);
        // A notification failure after commit cannot undo the durable take:
        // a dead receiver makes every post-commit send genuinely fail.
        let (moved_tx, moved_rx) = tokio::sync::mpsc::unbounded_channel();
        drop(moved_rx);
        let moved = crate::services::inventory::movement::move_item(
            &infinity_service::identity::Identity::from_session(&f.client.session), &f.db, &f.world, &f.sde,
            Some(f.system), moved_tx, &Container::Item(f.ship), last_ids[0], Some(last), None, None).await.unwrap();
        assert!(moved.is_some(), "the committed take survived real notification failures");
        let row = f.db.query_one("SELECT location_id, quantity FROM game.items WHERE item_id=$1", &[&moved.unwrap()]).await.unwrap();
        assert_eq!((row.get::<_, i64>("location_id"), row.get::<_, i64>("quantity")), (f.ship, 1));
        // The second pilot saw only source deltas, never private cargo rows.
        let seen: Vec<(i64, Option<i64>)> = std::iter::from_fn(|| notices.try_recv().ok())
            .filter(|(name, _)| name == "OnItemChange")
            .filter_map(|(_, args)| field(&args[0], "itemID").and_then(|v| v.as_int())
                .map(|id| (id, field(&args[0], "locationID").and_then(|v| v.as_int())))).collect();
        assert!(seen.iter().any(|&(id, loc)| id == loot_ids[0] && loc == Some(infinity_core::consts::LOCATION_JUNKYARD)), "whole removal source delta");
        assert!(seen.iter().any(|&(id, loc)| id == loot_ids[1] && loc == Some(root)), "partial remainder on the source id");
        assert!(seen.iter().all(|&(id, _)| id != split && id != kept && id != fitted), "never a private cargo row");
        f.world.remove_ball(f.system, rest).await;
        f.world.remove_ball(f.system, last).await;
        f.world.remove_ball(f.system, other_ship).await;
        fixture::cleanup(&f.db, other).await.unwrap();
    }).await;
    f.world.remove_ball(f.system, root).await;
    f.world.remove_ball(f.system, rest).await;
    fixture::cleanup(&f.db, f.fixture).await.unwrap();
    scenario.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn multi_add_claims_whole_roots_and_rolls_back_all_sources() {
    let mut f = space().await;
    let owner = f.fixture.character;
    let volume = f.sde.types.get(f.loot_type).unwrap().volume.unwrap();
    infinity_storage::dao::items::dogma::set_override(&f.db, f.ship, infinity_core::consts::dogma::ATTR_CAPACITY, volume * 10.0).await.unwrap();
    let (root, ids) = spawn(&f, owner, [50.0, 0.0, 0.0], vec![(f.loot_type, 2), (f.loot_type, 3)]).await;
    let (other, other_ids) = spawn(&f, owner, [60.0, 0.0, 0.0], vec![(f.loot_type, 1), (f.loot_type, 20)]).await;
    let scenario = crate::tests::catch_scenario(async {
        let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(f.ship)]).await;
        let kwargs = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO)))]);
        let args = [Value::list(ids.iter().copied().map(Value::Int)), Value::Int(root)];
        assert_eq!(call(&mut f.client, "MultiAdd", &params, &args, &kwargs).await.unwrap(), Value::None);
        assert!(view(&f, root).await.unwrap().is_empty());
        let rows = load_items(&f.db, &f.sde, ItemQuery::Ids(&ids)).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.owner_id == owner && row.location_id == f.ship && row.flag_id == FLAG_CARGO));
        assert_eq!(rows.iter().map(|row| row.quantity).sum::<i64>(), 5);
        let before = view(&f, other).await.unwrap();
        let args = [Value::list(other_ids.iter().copied().map(Value::Int)), Value::Int(other)];
        assert!(matches!(call(&mut f.client, "MultiAdd", &params, &args, &kwargs).await, Err(CallError::User { .. })));
        assert_eq!(view(&f, other).await.unwrap(), before);
        assert!(load_items(&f.db, &f.sde, ItemQuery::Ids(&other_ids)).await.unwrap().is_empty());
        // Two roots enter one atomic pickup; lack of room for the second
        // root cannot materialize the first root's slice.
        let (third, third_ids) = spawn(&f, owner, [70.0, 0.0, 0.0], vec![(f.loot_type, 1)]).await;
        let args = [Value::list([Value::Int(third_ids[0]), Value::Int(other_ids[1])])];
        assert!(matches!(call(&mut f.client, "MultiAdd", &params, &args, &kwargs).await, Err(CallError::User { .. })));
        assert_eq!(view(&f, third).await.unwrap()[0].1, 1);
        assert_eq!(view(&f, other).await.unwrap(), before);
        // The same multi-root input succeeds without a per-item transaction.
        let args = [Value::list([Value::Int(third_ids[0]), Value::Int(other_ids[0])])];
        call(&mut f.client, "MultiAdd", &params, &args, &kwargs).await.unwrap();
        assert!(view(&f, third).await.unwrap().is_empty());
        let taken = load_items(&f.db, &f.sde, ItemQuery::Ids(&[third_ids[0], other_ids[0]])).await.unwrap();
        assert_eq!(taken.len(), 2);
        assert!(taken.iter().all(|row| row.location_id == f.ship && row.owner_id == owner && row.quantity == 1));
        f.world.remove_ball(f.system, third).await;
    }).await;
    f.world.remove_ball(f.system, root).await;
    f.world.remove_ball(f.system, other).await;
    fixture::cleanup(&f.db, f.fixture).await.unwrap();
    scenario.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn actor_multi_add_plans_before_mutation_and_preserves_auto_merge() {
    let mut f = space().await;
    let owner = f.fixture.character;
    let (source, ids) = spawn(&f, owner, [50.0, 0.0, 0.0], vec![(f.loot_type, 2), (f.loot_type, 3)]).await;
    let (destination, destination_ids) = spawn(&f, owner, [60.0, 0.0, 0.0], vec![(f.loot_type, 1)]).await;
    let scenario = crate::tests::catch_scenario(async {
        let params = bound_params(&mut f.client, "GetInventoryFromId", &[Value::Int(destination)]).await;
        let kwargs = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO)))]);
        call(&mut f.client, "Add", &params, &[Value::Int(destination_ids[0]), Value::Int(destination)], &kwargs).await.unwrap();
        let before = view(&f, source).await.unwrap();
        let dest_before = view(&f, destination).await.unwrap();
        let args = [Value::list([Value::Int(ids[0]), Value::Int(i64::MAX)])];
        assert!(matches!(call(&mut f.client, "MultiAdd", &params, &args, &kwargs).await, Err(CallError::User { .. })));
        assert_eq!(view(&f, source).await.unwrap(), before);
        assert_eq!(view(&f, destination).await.unwrap(), dest_before);
        let args = [Value::list(ids.iter().copied().map(Value::Int)), Value::Int(source)];
        call(&mut f.client, "MultiAdd", &params, &args, &kwargs).await.unwrap();
        assert!(view(&f, source).await.unwrap().is_empty());
        let rows = view(&f, destination).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].1, rows[0].2, rows[0].3), (6, owner, FLAG_CARGO));
        assert!(load_items(&f.db, &f.sde, ItemQuery::Ids(&ids)).await.unwrap().is_empty());
    }).await;
    f.world.remove_ball(f.system, source).await;
    f.world.remove_ball(f.system, destination).await;
    fixture::cleanup(&f.db, f.fixture).await.unwrap();
    scenario.unwrap();
}
