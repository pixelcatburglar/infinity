use super::*;

#[test]
fn jump_rejects_invalid_wire_arguments() {
    let args = [Value::Int(42), Value::Int(i64::from(i32::MAX) + 1), Value::Float(900_000.0), Value::Bool(false)];
    assert_eq!(jump_arguments(&args), Some((42, i64::from(i32::MAX) + 1, 900_000.0, false)));
    for bad in [Value::Float(f64::NAN), Value::Float(f64::INFINITY), Value::Float(-1.0), Value::Bool(true)] {
        let mut input = args.clone(); input[2] = bad; assert!(jump_arguments(&input).is_none());
    }
    let mut input = args.clone(); input[0] = Value::Bool(true); assert!(jump_arguments(&input).is_none());
    input = args.clone(); input[3] = Value::Int(1); assert!(jump_arguments(&input).is_none());
    assert!(jump_arguments(&args[..3]).is_none());
}

#[test]
fn clone_name_is_unicode_and_bounded_by_characters() {
    let valid = [Value::Int(1), Value::unicode("克".repeat(MAX_CLONE_NAME_LENGTH))];
    assert!(clone_name_arguments(&valid).is_some());
    let long = [Value::Int(1), Value::unicode("克".repeat(MAX_CLONE_NAME_LENGTH + 1))];
    assert!(clone_name_arguments(&long).is_none());
    assert!(clone_name_arguments(&[Value::Int(1), Value::str("name")]).is_none());
}

#[test]
fn clone_rows_preserve_large_clone_identifiers() {
    let id = i64::from(i32::MAX) + 123;
    let value = clone_rows(&[clone_dao::CloneRow {
        clone_id: id, owner_id: 42, location_id: 60000001, kind: clone_dao::CloneLocation::Station, name: String::from("克隆"),
    }]).unwrap();
    let Value::Reduce { data, .. } = value else { panic!("expected CRowset") };
    let parts = data.items().unwrap();
    let args = parts[1].items().unwrap();
    let descriptor = DbRowDescriptor::from_value(&args[0]).unwrap();
    let rows = args[1].items().unwrap();
    assert_eq!(descriptor.get(&rows[0], "jumpCloneID"), Some(Value::Int(id)));
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated database with SDE"]
async fn ship_clone_state_requires_no_arguments() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let ship_type = sde.types.iter().find(|item| item.category_id == Some(infinity_core::consts::CATEGORY_SHIP)).expect("SDE ship").type_id;
    let system = sde.map.systems().next().expect("SDE system").solar_system_id;
    let mut fixture = crate::services::tests::fixture::create_ship(&db, ship_type, crate::services::tests::fixture::ShipLocation::Space { system }, &[]).await.unwrap();
    let guest = crate::services::tests::fixture::create(&db).await.unwrap();
    let mut carried = None;
    let mut owned_clone = None;
    let scenario = crate::tests::catch_scenario(async {
        let (mut client, _peer) = crate::services::tests::client_with_sde(db.clone(), fixture.character, std::sync::Arc::clone(&sde)).await;
        client.login.user_id = fixture.account;
        client.session.apply(vec![("userid", Value::Int(fixture.account)), ("shipid", Value::Int(fixture.ship))]);
        assert_eq!(client.login.role, 0);
        assert_eq!(ship_clone_state(&client, &[]).await.unwrap(), clone_rows(&[]).unwrap());
        assert!(ship_clone_state(&client, &[Value::Int(1)]).await.is_err());
        let own = clone_dao::create_on_ship(&db, fixture.character, fixture.ship).await.unwrap();
        owned_clone = Some(own.clone_id);
        let foreign = crate::services::tests::fixture::carried_clone(&db, &sde, guest.character, fixture.ship).await;
        carried = Some(foreign);
        let rows = clone_dao::carrier_clones(&db, &[fixture.ship]).await.unwrap();
        assert_eq!(rows.iter().map(|row| row.owner_id).collect::<Vec<_>>(), vec![fixture.character, guest.character]);
        assert_eq!(ship_clone_state(&client, &[]).await.unwrap(), clone_rows(&rows).unwrap());
        let before = crate::services::tests::fixture::carried_snapshot(&db, foreign).await;
        assert!(mutate(&mut client, Mutation::Rename(foreign.clone_id, "forbidden".into())).await.is_err());
        assert_eq!(crate::services::tests::fixture::carried_snapshot(&db, foreign).await, before);
        let character = fixture.character;
        let replacement = db.transaction(|tx, _: &mut ()| Box::pin(async move {
            let ship = infinity_storage::dao::items::creation::positioned(tx, ship_type, character, system, [0.0; 3]).await?;
            infinity_storage::dao::items::ship_assembly::begin_new(tx, &[ship]).await?;
            Ok::<_, infinity_storage::Error>(ship)
        }), |ship, ()| async move { Ok(ship) }).await.unwrap();
        fixture.items.push(replacement);
        infinity_storage::dao::characters::selection::set_ship(&db, fixture.character, replacement).await.unwrap();
        assert!(ship_clone_state(&client, &[]).await.is_err());
        assert!(mutate(&mut client, Mutation::Destroy(foreign.clone_id)).await.is_err());
        assert_eq!(crate::services::tests::fixture::carried_snapshot(&db, foreign).await, before);
        mutate(&mut client, Mutation::Rename(own.clone_id, "owner".into())).await.unwrap();
        mutate(&mut client, Mutation::Destroy(own.clone_id)).await.unwrap();
        assert!(clone_dao::clones(&db, fixture.character).await.unwrap().is_empty());
        infinity_storage::dao::characters::selection::set_ship(&db, fixture.character, fixture.ship).await.unwrap();
        mutate(&mut client, Mutation::Destroy(foreign.clone_id)).await.unwrap();
        crate::services::tests::fixture::assert_consumed(&before,
            &crate::services::tests::fixture::carried_snapshot(&db, foreign).await,
            fixture.character, Some(fixture.character), foreign.implant_type, fixture.ship);
    }).await;
    if let Some(carried) = carried { crate::services::tests::fixture::cleanup_carried(&db, carried).await; }
    if let Some(clone) = owned_clone { clone_dao::destroy(&db, clone, fixture.character).await.unwrap(); }
    crate::services::tests::fixture::cleanup(&db, guest).await.unwrap();
    crate::services::tests::fixture::cleanup_ship(&db, None, fixture).await.unwrap();
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}

#[test]
fn clone_rows_refuse_an_owner_outside_signed_i4() {
    let row = clone_dao::CloneRow { clone_id: 1, owner_id: i64::from(i32::MAX) + 1, location_id: 1, kind: clone_dao::CloneLocation::Ship, name: String::new() };
    assert!(clone_rows(&[row]).is_err());
}
