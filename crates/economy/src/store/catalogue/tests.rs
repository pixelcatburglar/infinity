use super::*;
#[test]
fn service_prices_use_only_positive_retail_prices() {
    assert_eq!(service_price(None, 100.0, 50), 50);
    assert_eq!(service_price(Some(0.0), 100.0, 50), 50);
    assert_eq!(service_price(Some(-1.0), 100.0, 50), 50);
    assert_eq!(service_price(Some(240.0), 100.0, 50), 2);
    assert_eq!(service_price(Some(1.0), 100.0, 50), 1);
}

#[test]
fn retail_price_filter_matches_postgres_float_ordering() {
    use infinity_sde::prices::positive_price;
    assert!(positive_price(f64::NAN));
    assert!(positive_price(f64::INFINITY));
    assert!(positive_price(1.0));
    assert!(!positive_price(0.0));
    assert!(!positive_price(-1.0));
    assert!(!positive_price(f64::NEG_INFINITY));
    assert_eq!(service_price(Some(f64::NAN), 100.0, 50), 1);
}

#[test]
fn hidden_and_retired_experts_are_not_saleable() {
    let mut definition = infinity_sde::expert_systems::ExpertSystem { type_id: 1, duration_days: 1, duration_filetime: 1, skills: vec![], associated_ship_types: vec![], hidden: false, retired: false };
    assert!(expert_saleable(&definition));
    definition.hidden = true;
    assert!(!expert_saleable(&definition));
    definition.hidden = false;
    definition.retired = true;
    assert!(!expert_saleable(&definition));
}

#[test]
fn expert_offer_wire_shape_roundtrips() {
    for (type_id, price) in [(57207_i32, 15), (86227_i32, 50)] {
        let id = i64::from(type_id);
        let offer = Offer { id, type_id, quantity: 1, name: "expert".into(), image: "icon".into(), category: 202, price, daily: false };
        let expected_product = Value::dict([
            ("id", Value::Int(id)), ("name", Value::unicode("expert")), ("href", Value::unicode("")),
            ("typeId", Value::Int(id)), ("quantity", Value::Int(1)), ("productName", Value::unicode("expert")),
            ("imageUrl", Value::unicode("icon")),
        ]);
        let product = product_json(&offer);
        assert_eq!(product, expected_product);
        let json = offer_json(&offer, true);
        assert_eq!(json, Value::dict([
            ("id", Value::Int(id)), ("name", Value::unicode("expert")), ("description", Value::unicode("")),
            ("href", Value::unicode("")),
            ("offerPricings", Value::list([Value::dict([("currency", Value::str("PLX")), ("price", Value::Int(price)), ("basePrice", Value::Int(price))])])),
            ("imageUrl", Value::unicode("icon")), ("products", Value::list([expected_product])),
            ("categories", Value::list([Value::dict([("id", Value::Int(202))])])),
            ("label", Value::None), ("canPurchase", Value::Bool(true)), ("singlePurchase", Value::Bool(false)),
            ("sortPriority", Value::Int(id)),
        ]));
        assert_eq!(marshal::loads(&marshal::dumps(&product)).unwrap(), product);
        assert_eq!(marshal::loads(&marshal::dumps(&json)).unwrap(), json);
    }
    let category = category_json(&Category { id: 202, name: "expert".into(), parent: Some(2), home: false });
    assert_eq!(category, Value::dict([
        ("id", Value::Int(202)), ("name", Value::unicode("expert")), ("href", Value::unicode("")),
        ("parent", Value::dict([("id", Value::Int(2))])), ("tags", Value::list([Value::unicode("expert system")])),
        ("isHomePage", Value::Bool(false)), ("sortPriority", Value::Int(202)),
    ]));
    assert_eq!(marshal::loads(&marshal::dumps(&category)).unwrap(), category);
}

