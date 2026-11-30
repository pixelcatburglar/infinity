//! Pure positional-catalogue parsing and race-suffix invariants.
use super::*;

#[test]
fn race_suffixes_are_exact() {
    for (race, suffix) in [(1, "Caldari"), (2, "Minmatar"), (4, "Amarr"), (8, "Gallente")] {
        assert_eq!(race_suffix(Some(race)), Some(suffix), "race {race}");
    }
    for race in [None, Some(0), Some(3), Some(16)] {
        assert_eq!(race_suffix(race), None, "race {race:?}");
    }
}

#[test]
fn catalogue_derives_shape_contract_and_rejects_conflicts() {
    let content = r#"{"arc_path_half_angle_proxy":15.0,"weapons":[{"type_id":1,"classification":"cylinder","mode":"point","guid_family":"SWDamageBeam"}]}"#;
    let catalogue = SuperWeapons::parse(content).unwrap();
    let definition = catalogue.get(1).unwrap();
    assert_eq!((definition.classification, definition.mode, definition.family, definition.effect),
        (Classification::Cylinder, Mode::Point, GuidFamily::DamageBeam, EFFECT_DOOMSDAY_BEAM_DOT));
    assert!(definition.race_id.is_none());
    assert!(SuperWeapons::parse(&content.replace("point", "slash")).is_err());
}
