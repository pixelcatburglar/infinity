//! Legacy orbital-settings consumers and the explicit PI asset-preserving refusal.
//! Database scenarios use the existing isolated player fixture; no production
//! rows are modified to manufacture an internal failure.
use marshal::Value;
use infinity_service::{call::{Call, CallError}, values::{keyval, value_field}};
use infinity_storage::dao::skyhooks::SettingsRow;
use super::planet_orbital_registry_broker::{decode, encode};

#[test]
fn orbital_settings_submit_round_trips_all_tax_bands_and_access_fields() {
    let settings = SettingsRow { item_id: 101, reinforce_hour: 17,
        tax_rates: [Some(0.01), Some(0.02), None, Some(0.04), Some(0.05), Some(0.06), Some(0.07)],
        standing: -5.0, allow_alliance: true, allow_standings: false, take_acl: Some(102) };
    // ApplyAttributes unpacks exactly six fields, then Submit wraps the seven
    // tax fields in a KeyVal and sends the orbital ID before those six fields.
    let result = encode(&settings);
    let Value::Tuple(fields) = result else { panic!("settings must be a tuple") };
    assert_eq!(fields.len(), 6);
    let taxes = &fields[1];
    assert_eq!(value_field(taxes, "standingHorrible"), Some(&Value::None));
    assert_eq!(value_field(taxes, "standingHigh"), Some(&Value::Float(0.07)));
    let mut args = vec![Value::Int(settings.item_id)];
    args.extend(fields);
    let updated = decode(&args).unwrap();
    assert_eq!(updated.item_id, settings.item_id);
    assert_eq!(updated.reinforce_hour, settings.reinforce_hour);
    assert_eq!(updated.tax_rates, settings.tax_rates);
    assert_eq!(updated.standing, settings.standing);
    assert_eq!((updated.allow_alliance, updated.allow_standings, updated.take_acl), (true, false, Some(102)));
    args[2] = keyval([("corporation", Value::Float(0.1))]);
    assert!(matches!(decode(&args), Err(CallError::User { .. })), "a partial tax update must not erase standing bands");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn pi_import_export_refuses_without_items_wallet_or_notifications() {
    use crate::services::{self, tests::fixture};
    use infinity_core::consts::FLAG_HANGAR;
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let (mut client, _peer) = services::tests::client(db.clone(), owner.character).await;
    let result = crate::tests::catch_scenario(async {
        let station = client.sde.map.stations().find(|row| row.solar_system_id.is_some()).unwrap().station_id;
        let ty = fixture::market_type_ids(&client.sde).next().unwrap();
        let item = infinity_storage::dao::items::transfers::insert(&db, ty, owner.character, station, FLAG_HANGAR, 10).await.unwrap();
        client.session.apply(vec![("stationid", Value::Int(station))]);
        let before = fixture::market_fingerprint(&db, &[owner.character], &[owner.character]).await.unwrap();
        let params = Value::tuple([Value::Int(item)]);
        let args = [Value::Int(1), Value::Dict(vec![(Value::Int(item), Value::Int(5))]), Value::Dict(vec![(Value::Int(i64::from(ty)), Value::Int(3))]), Value::Float(0.1)];
        let kwargs = Value::None;
        let call = Call { request: None, service: "invInventory", method: "ImportExportWithPlanet", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
        let (tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = tx;
        client.outbox.clear();
        assert!(matches!(services::dispatch(&mut client, &call).await, Err(CallError::User { dict, .. })
            if dict.iter().any(|(key,value)| key == "notify" && value == &Value::unicode(infinity_core::messages::skyhooks::PI_UNAVAILABLE))));
        assert_eq!(fixture::market_fingerprint(&db, &[owner.character], &[owner.character]).await.unwrap(), before);
        assert!(client.outbox.is_empty());
        assert!(notifications.try_recv().is_err());
    }).await;
    fixture::cleanup(&db, owner).await.unwrap();
    if let Err(error) = result { std::panic::resume_unwind(error); }
}
