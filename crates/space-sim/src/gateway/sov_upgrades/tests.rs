//! Original-parser response shape: priority, actual power state and fuel widths.
use super::*;
use prost_reflect::ReflectMessage;
use prost::Message;
use crate::{lua::content::sov_upgrades::{UpgradeDefinition, FuelRequirement}, services::sov_upgrades::model::{InstalledUpgrade, FuelSnapshot, FuelLevel, ONLINE, LOW}};
#[test]
fn ordered_hub_response_and_fuel_snapshot_keep_authoritative_values() {
    let definitions = Definitions { version: "synthetic".into(), sources: vec!["synthetic fixture".into()], drone_regions: vec![], drone_faction: 1, upgrades: vec![
        UpgradeDefinition { type_id: 1, power_required: 5, power_produced: 0, workforce_required: 7, workforce_produced: 0,
            fuel: vec![FuelRequirement { type_id: 3, per_hour: 8, startup: 9 }], mutually_exclusive_group: None, effects: vec![] },
        UpgradeDefinition { type_id: 2, power_required: 11, power_produced: 0, workforce_required: 13, workforce_produced: 0,
            fuel: vec![], mutually_exclusive_group: None, effects: vec![] },
    ] };
    let state = HubUpgrades { hub: 100, last_updated: infinity_core::time::filetime_ticks_from_seconds(1) + infinity_core::consts::FILETIME_UNIX_EPOCH,
        definition_version: definitions.version.clone(), upgrades: vec![
            InstalledUpgrade { type_id: 2, configured_online: true, power_state: LOW },
            InstalledUpgrade { type_id: 1, configured_online: true, power_state: ONLINE },
        ] };
    let encoded = wire::hub_upgrades(&state, &definitions).unwrap();
    let decoded = DynamicMessage::decode(encoded.descriptor(), encoded.encode_to_vec().as_slice()).unwrap();
    let rows = decoded.get_field_by_name("upgrades").unwrap();
    let rows = rows.as_list().unwrap();
    let first = rows[0].as_message().unwrap();
    assert_eq!(wire::id(&message::msg_field(first, "identifier").unwrap(), "upgrade_type").unwrap(), 2);
    let attributes = message::msg_field(first, "attributes").unwrap();
    assert_eq!(attributes.get_field_by_name("power_state").unwrap().as_enum_number(), Some(LOW));
    let notice = wire::notice(wire::SIMULATED, &state, &definitions).unwrap();
    assert_eq!(message::msg_field(&notice, "hub_upgrades").unwrap().encode_to_vec(), encoded.encode_to_vec());
    let mut fuel = FuelSnapshot { last_updated: state.last_updated, fuels: vec![FuelLevel { type_id: 3, amount: 42, burned_per_hour: 8 }] };
    let response = super::super::sov_fuel::snapshot(&fuel).unwrap();
    let rows = response.get_field_by_name("fuels").unwrap();
    assert_eq!(rows.as_list().unwrap()[0].as_message().unwrap().get_field_by_name("amount").unwrap().as_u32(), Some(42));
    fuel.fuels[0].amount = i64::from(u32::MAX) + 1;
    assert!(super::super::sov_fuel::snapshot(&fuel).is_err(), "never truncate a balance to the client's uint32");
}
