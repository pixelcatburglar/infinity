use super::*;
fn row(item: i64, attribute: i32, damage: f64, max: f64, unit: f64, module: bool) -> Quote {
    Quote { item, type_id: 1, group: 1, category: 1, attribute, damage, max, unit, module }
}

#[test]
fn ship_layers_are_one_quote_and_one_rounded_cost() {
    let rows = vec![row(1, ATTR_HULL_DAMAGE, 1.2, 100.0, 2.0, false), row(1, ATTR_ARMOR_DAMAGE, 2.2, 100.0, 2.0, false)];
    let wire = wire_rows(&rows);
    assert_eq!(wire, vec![keyval([
        ("itemID", Value::Int(1)), ("typeID", Value::Int(1)), ("groupID", Value::Int(1)),
        ("damage", Value::Float(3.4000000000000004)), ("maxHealth", Value::Float(100.0)),
        ("repairable", Value::Bool(true)), ("costToRepairOneUnitOfDamage", Value::Float(2.0)),
    ])]);
    assert!(wire_rows(&[]).is_empty());
    let module = row(2, ATTR_HULL_DAMAGE, 1.0, 10.0, 0.0, true);
    assert_eq!(wire_rows(&[module]), vec![keyval([
        ("itemID", Value::Int(2)), ("typeID", Value::Int(1)), ("groupID", Value::Int(1)),
        ("damage", Value::Float(1.0)), ("maxHealth", Value::Float(10.0)),
        ("repairable", Value::Bool(false)), ("costToRepairOneUnitOfDamage", Value::Float(0.0)),
    ])]);
    assert_eq!(total_cost(&rows), 8.0);
    assert_eq!(fraction(4.0, total_cost(&rows), false), Some(0.5));
}

#[test]
fn payment_validation_refuses_invalid_and_module_partial() {
    for payment in [f64::NAN, f64::INFINITY, -1.0, 0.0, 11.0] {
        assert_eq!(fraction(payment, 10.0, false), None);
    }
    assert_eq!(fraction(5.0, 10.0, true), None);
    assert_eq!(fraction(10.0, 10.0, true), Some(1.0));
}

#[test]
fn reordered_full_payment_uses_wallet_precision() {
    let client = 0.1_f64 + 0.2 + 0.3;
    let server = 0.3_f64 + 0.2 + 0.1;
    assert_ne!(client, server);
    assert_eq!(fraction(client, server, true), Some(1.0));
    assert_eq!(fraction(client, server, false), Some(1.0));
    assert_eq!(fraction(0.304, server, false), Some(0.5));
    assert_eq!(fraction(0.004, server, false), None);
    assert_eq!(fraction(0.61, server, false), None);
    assert_eq!(fraction(0.59, server, true), None);
}

#[test]
fn client_repairable_whitelist_requires_singleton() {
    for category in [CATEGORY_DEPLOYABLE, CATEGORY_SHIP, CATEGORY_DRONE, CATEGORY_STARBASE, CATEGORY_MODULE, CATEGORY_STRUCTURE_MODULE] {
        assert!(repairable(true, Some(category), None));
        assert!(!repairable(false, Some(category), None));
    }
    for group in CARGO_CONTAINER_GROUPS.into_iter().chain([GROUP_TOOL]) {
        assert!(repairable(true, None, Some(group)));
        assert!(!repairable(false, None, Some(group)));
    }
    assert!(!repairable(true, None, None));
    assert!(!repairable(true, Some(999), Some(999)));
}
