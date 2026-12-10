//! Bound Add/MultiAdd compression using a live fitted compressor and shared bays.
use super::*;
use infinity_core::consts::dogma::{ATTR_ACTIVATION_REQUIRES_ACTIVE_INDUSTRIAL_CORE, ATTR_CAPACITOR_NEED,
    ATTR_CAPACITY, ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST, ATTR_CPU, ATTR_POWER, EFFECT_INDUSTRIAL_ITEM_COMPRESSION};
use infinity_storage::dao::items::{dogma, transfers};

async fn compression_rpc(client: &mut Client, method: &str, args: &[Value]) -> CallResult {
    crate::services::dispatch(client, &Call { request: None, service: "inSpaceCompressionMgr", method,
        args, kwargs: &Value::None, bound: false, bind_params: None }).await
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn add_and_multiadd_compress_atomically_preserve_bindings_and_refuse_bound_take() {
    let mut f = setup().await;
    let mut extra_items = Vec::new();
    let scenario = crate::tests::catch_scenario(async {
        let sde = f.client.sde.clone();
        let system = sde.map.systems().next().unwrap().solar_system_id;
        let (pilot, host) = (f.pilot, f.host);
        f.client.world.unobserve(f.actor.character);
        f.client.world.remove_ball(f.system, pilot).await;
        f.client.world.remove_ball(f.system, host).await;
        f.system = system;
        for (id, owner) in [(pilot, f.actor.character), (host, f.owner.character)] {
            move_fixture_item(&f.db, &sde, id, owner, system).await;
        }
        f.client.session.apply(vec![("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
        f.client.world.system(system).await.unwrap();
        let pilot_ball = ball(f.hull_type, f.corp, pilot, f.actor.character, 0.0, Some(f.actor.character));
        let host_ball = ball(f.hull_type, f.corp, host, f.owner.character, 2600.0, None);
        f.client.world.with(system, move |actor| { actor.insert(pilot_ball); actor.insert(host_ball); }).await.unwrap();
        f.client.world.observe(system, f.client.login.client_id, pilot, f.client.destiny_tx.clone()).await.unwrap();
        let (module_type, raw, output) = sde.types.iter().filter(|ty| ty.effects().iter()
            .any(|effect| effect.effect_id == EFFECT_INDUSTRIAL_ITEM_COMPRESSION)).find_map(|module| {
            let list = module.attribute(ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST)? as i64;
            sde.types.iter().find_map(|ty| {
                let output = sde.compression.get(ty.type_id)?;
                let compressed = sde.types.get(output)?;
                (sde.typelists.contains(list, ty.type_id, ty.group_id, ty.category_id)
                    && ty.volume? > compressed.volume? * 10.0 && compressed.volume? > 0.0)
                    .then_some((module.type_id, ty.type_id, output))
            })
        }).expect("compressor and compressible resource from real SDE");
        let (_, _, first_slot) = crate::services::effects::fitting::rack(&sde.types, module_type).expect("compressor rack");
        let module = transfers::insert(&f.db, module_type, f.actor.character, f.pilot, first_slot, 1).await.unwrap();
        extra_items.push(module);
        f.db.execute("UPDATE game.items SET singleton=true, online=true WHERE item_id=$1", &[&module]).await.unwrap();
        for attribute in [ATTR_CPU, ATTR_POWER, ATTR_CAPACITOR_NEED, ATTR_ACTIVATION_REQUIRES_ACTIVE_INDUSTRIAL_CORE] {
            dogma::set_override(&f.db, module, attribute, 0.0).await.unwrap();
        }
        infinity_storage::dao::items::inventory::delete(&f.db, f.own_cargo).await.unwrap();
        let output_unit = sde.types.get(output).unwrap().volume.unwrap();
        dogma::set_override(&f.db, f.pilot, ATTR_CAPACITY, output_unit * 10.0).await.unwrap();
        let cold = crate::services::crimewatch::law::LawCold::acquire(&f.client.world).await;
        let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: f.pilot, type_id: f.hull_type,
            owner_id: f.actor.character, corporation_id: f.corp, alliance_id: 0, pos: [0.0; 3] };
        let mut prepared = crate::services::ship::balls::piloted(&f.db, sde.clone(), &row, f.actor.character, 0.0).await.unwrap();
        crate::services::ship::balls::bind_law(&mut prepared, &f.client.world, &cold).await.unwrap();
        let ship = f.pilot;
        f.client.world.with(f.system, move |actor| {
            actor.take(ship);
            prepared.install(actor, |actor, ball| actor.add_ship(ball));
        }).await.unwrap();
        drop(cold);
        let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = sender.clone();
        f.client.world.register_pilot(f.actor.character, sender);
        let args = [Value::Int(module), Value::str("industrialItemCompression"), Value::None, Value::Int(0)];
        crate::services::dispatch(&mut f.client, &Call { request: None, service: "dogmaIM", method: "Activate",
            args: &args, kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap();
        let mut active = false;
        for _ in 0..30 {
            if f.client.world.with(f.system, move |actor| actor.compressor_module_active(ship, module)).await == Some(true) { active = true; break; }
            assert!(f.client.world.after(f.system, 100).await, "actor stopped during activation");
        }
        assert!(active, "real compressor activation did not start");
        compression_rpc(&mut f.client, "SetAutoCompressionEnabled", &[Value::Int(module), Value::Bool(true)]).await.unwrap();
        let actor_sde = sde.clone();
        assert!(f.client.world.with(f.system, move |actor| actor.auto_compresses(ship, raw, &actor_sde)).await.unwrap());
        let first = transfers::insert(&f.db, raw, f.actor.character, f.host, FLAG_FLEET_HANGAR, 5).await.unwrap();
        extra_items.push(first);
        let second = transfers::insert(&f.db, raw, f.actor.character, f.host, FLAG_FLEET_HANGAR, 3).await.unwrap();
        extra_items.push(second);
        infinity_storage::dao::items::soul_bound::bind(&f.db, first, f.actor.character).await.unwrap();
        let bind = Value::tuple([Value::Int(f.pilot)]);
        let partial = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO))), ("qty", Value::Int(2))]);
        let args = [Value::Int(first), Value::Int(f.host)];
        crate::services::dispatch(&mut f.client, &Call { request: None, service: super::super::super::INVENTORY,
            method: "Add", args: &args, kwargs: &partial, bound: true, bind_params: Some(&bind) }).await.unwrap();
        let left = load_items(&f.db, &sde, ItemQuery::Id(first)).await.unwrap().pop().unwrap();
        assert_eq!((left.type_id, left.location_id, left.quantity, left.binding_owner), (raw, f.host, 3, Some(f.actor.character)));
        let cargo = Value::dict([("flag", Value::Int(i64::from(FLAG_CARGO)))]);
        let args = [Value::list([Value::Int(first), Value::Int(second)]), Value::Int(f.host)];
        crate::services::dispatch(&mut f.client, &Call { request: None, service: super::super::super::INVENTORY,
            method: "MultiAdd", args: &args, kwargs: &cargo, bound: true, bind_params: Some(&bind) }).await.unwrap();
        let contents = load_items(&f.db, &sde, ItemQuery::LocationFlags(f.pilot, &[FLAG_CARGO])).await.unwrap();
        assert_eq!(contents.iter().filter(|item| item.type_id == output).map(|item| item.quantity).sum::<i64>(), 8);
        assert_eq!(contents.iter().filter(|item| item.type_id == output && item.binding_owner == Some(f.actor.character)).map(|item| item.quantity).sum::<i64>(), 5);
        assert!(contents.iter().all(|item| item.type_id != raw));
        assert!(load_items(&f.db, &sde, ItemQuery::Ids(&[first, second])).await.unwrap().is_empty());
        assert!(std::iter::from_fn(|| notices.try_recv().ok()).any(|(name, _)| name == "OnItemChange"));
        let allowed = transfers::insert(&f.db, raw, f.actor.character, f.host, FLAG_FLEET_HANGAR, 1).await.unwrap();
        extra_items.push(allowed);
        let bound = transfers::insert(&f.db, raw, f.owner.character, f.host, FLAG_FLEET_HANGAR, 1).await.unwrap();
        extra_items.push(bound);
        infinity_storage::dao::items::soul_bound::bind(&f.db, bound, f.owner.character).await.unwrap();
        let args = [Value::list([Value::Int(allowed), Value::Int(bound)]), Value::Int(f.host)];
        assert!(crate::services::dispatch(&mut f.client, &Call { request: None, service: super::super::super::INVENTORY,
            method: "MultiAdd", args: &args, kwargs: &cargo, bound: true, bind_params: Some(&bind) }).await.is_err());
        let unchanged = load_items(&f.db, &sde, ItemQuery::Ids(&[allowed, bound])).await.unwrap();
        assert_eq!(unchanged.len(), 2);
        assert!(unchanged.iter().all(|item| item.location_id == f.host && item.type_id == raw && item.quantity == 1));
        compression_rpc(&mut f.client, "SetAutoCompressionEnabled", &[Value::Int(module), Value::Bool(false)]).await.unwrap();
        dogma::set_override(&f.db, f.pilot, ATTR_CAPACITY, 1_000_000.0).await.unwrap();
        let args = [Value::Int(allowed), Value::Int(f.host)];
        crate::services::dispatch(&mut f.client, &Call { request: None, service: super::super::super::INVENTORY,
            method: "Add", args: &args, kwargs: &cargo, bound: true, bind_params: Some(&bind) }).await.unwrap();
        let raw_item = load_items(&f.db, &sde, ItemQuery::Id(allowed)).await.unwrap().pop().unwrap();
        assert_eq!((raw_item.type_id, raw_item.location_id), (raw, f.pilot));
        let args = [Value::Int(module), Value::str("industrialItemCompression")];
        crate::services::dispatch(&mut f.client, &Call { request: None, service: "dogmaIM", method: "Deactivate",
            args: &args, kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap();
    }).await;
    crate::services::combat::reset(&f.client);
    f.client.world.unobserve(f.actor.character);
    f.client.world.unregister_pilot_generation(f.actor.character, None);
    for ship in [f.pilot, f.host] {
        f.client.world.remove_ball(f.system, ship).await;
        crate::services::combat::forget_ship(ship);
    }
    for location in [f.pilot, f.host, f.stored] {
        extra_items.extend(load_items(&f.db, &f.client.sde, ItemQuery::Location(location)).await.unwrap()
            .into_iter().map(|item| item.item_id));
    }
    extra_items.sort_unstable();
    extra_items.dedup();
    for id in extra_items {
        infinity_storage::dao::items::inventory::delete(&f.db, id).await.unwrap();
    }
    cleanup(f).await;
    scenario.unwrap();
}
