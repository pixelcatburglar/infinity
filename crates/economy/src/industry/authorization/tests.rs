use super::*;

fn location(item_id: i64, flag_id: i32, can_take: bool) -> Location {
    Location { item_id, type_id: 50, owner_id: 60, flag_id, can_view: true, can_take }
}

#[test]
fn location_wire_shapes_resolve_only_canonical_custody() {
    let allowed = location(101, FLAG_CORP_SAG1, true);
    let view_only = location(101, FLAG_CORP_SAG1 + 1, false);
    let locations = [allowed.clone(), view_only.clone()];
    let wire = allowed.value();
    assert!(matches!(wire, Value::Reduce { .. }));
    let selected = select_location(Some(&wire), &locations, true).ok().unwrap();
    assert_eq!((selected.item_id, selected.type_id, selected.owner_id, selected.flag_id), (101, 50, 60, FLAG_CORP_SAG1));
    let forged = Value::instance("industry.job.Location", [
        ("itemID", Value::Int(101)), ("flagID", Value::Int(i64::from(view_only.flag_id))),
        ("typeID", Value::Int(999)), ("ownerID", Value::Int(999)),
        ("canView", Value::Bool(true)), ("canTake", Value::Bool(true)),
    ]);
    assert!(select_location(Some(&forged), &locations, true).is_err());
    let selected = select_location(Some(&forged), &locations, false).ok().unwrap();
    assert_eq!((selected.type_id, selected.owner_id, selected.can_take), (50, 60, false));
    for (item, flag) in [(102, i64::from(FLAG_CORP_SAG1)), (101, i64::from(FLAG_CORP_SAG1 + 2)), (101, i64::from(i32::MAX) + 1)] {
        let request = Value::instance("industry.job.Location", [("itemID", Value::Int(item)), ("flagID", Value::Int(flag))]);
        assert!(select_location(Some(&request), &locations, false).is_err());
    }
    assert!(select_location(None, &locations, false).is_err());
    for malformed in [Value::None, Value::Int(1), Value::dict([("itemID", Value::Int(101))]), Value::instance("industry.job.Location", [("itemID", Value::Int(101)), ("flagID", Value::Bool(true))])] {
        assert!(select_location(Some(&malformed), &locations, false).is_err());
    }
    let personal = location(103, FLAG_HANGAR, true);
    assert_eq!(select_location(None, &[personal], true).ok().unwrap().item_id, 103);
}

