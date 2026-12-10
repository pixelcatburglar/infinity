//! Synthetic fragment-to-wire consumer regression; real DB/player flow is in
//! sovereignty integration tests and shares the production gateway request path.
use super::*;

#[cfg(feature = "tests-content")]
pub(crate) async fn send(gateway: &super::super::Gateway, payload: &DynamicMessage, user: i64, character: i64) -> infinity_wire::protocol::Response {
    super::super::requests::handle_request(gateway, super::super::tests::envelope(payload, user, character, vec![1; infinity_core::consts::UUID_LEN]), None).await
}

#[test]
fn resource_fragments_preserve_split_definition_on_wire() {
    let rows = vec![r#"{"_key":1,"power":7}"#.into(), r#"{"_key":1,"workforce":9}"#.into(),
        r#"{"_key":1,"reagent":{"type_id":2,"cycle_period":11,"amount_per_cycle":13,"secured_capacity":17,"secured_percentage":50,"unsecured_capacity":19}}"#.into()];
    let resources = infinity_sde::sov_resources::Resources::from_rows(rows.clone(), vec![r#"{"_key":3,"power":23}"#.into()]).unwrap();
    let definition = Definitions { resources, major: 1, minor: 0, patch: 0, digest: "a".repeat(64) };
    let response = planet_response(PLANETS, &definition).unwrap();
    let planets = response.get_field_by_name("definitions").unwrap();
    let planet = planets.as_list().unwrap()[0].as_message().unwrap();
    assert_eq!(planet.get_field_by_name("power").unwrap().as_u64(), Some(7));
    let reagents = planet.get_field_by_name("reagent_definitions").unwrap();
    let reagent = reagents.as_list().unwrap()[0].as_message().unwrap();
    let split = message::msg_field(reagent, "definition").unwrap();
    assert_eq!(split.get_field_by_name("amount_per_cycle").unwrap().as_u32(), Some(13));
    assert_eq!(split.get_field_by_name("secured_capacity").unwrap().as_u32(), Some(17));
    assert_eq!(split.get_field_by_name("unsecured_capacity").unwrap().as_u32(), Some(19));
    assert_eq!(message::msg_field(&split, "cycle_period").unwrap().get_field_by_name("seconds").unwrap().as_i64(), Some(11));
    let mut duplicate = rows;
    duplicate.push(r#"{"_key":1,"power":7}"#.into());
    assert!(infinity_sde::sov_resources::Resources::from_rows(duplicate, vec![r#"{"_key":3,"power":23}"#.into()]).is_err());
    assert!(infinity_sde::sov_resources::Resources::from_rows(vec![r#"{"_key":1,"power":7}"#.into()], vec![r#"{"_key":3,"power":23}"#.into()]).is_err());
}

/// The bytecode probe uses the real resource encoder, without widening it in production.
pub(crate) fn capture_planets(definitions: &Definitions) -> DynamicMessage {
    planet_response(PLANETS, definitions).unwrap()
}
