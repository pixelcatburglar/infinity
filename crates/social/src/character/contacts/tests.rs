use super::*;
#[test]
fn validates_contact_arguments_and_batches() {
    let good = [Value::Int(123), Value::Float(-10.0), Value::Bool(true), Value::Int(1), Value::unicode("hello")];
    let parsed = parse_contact(&good, false).ok().unwrap();
    assert_eq!((parsed.id, parsed.relationship, parsed.watchlist, parsed.notify), (123, -10.0, true, true));
    assert!(parse_contact(&[Value::Int(123)], false).unwrap_or_else(|_| panic!("agent form")).agent);
    assert!(parse_contact(&[Value::Int(123)], true).is_err());
    for bad in [Value::Float(f64::NAN), Value::Float(f64::INFINITY), Value::Float(10.01), Value::Bool(true)] {
        assert!(relationship(&bad).is_err());
    }
    assert!(id(&Value::Bool(true)).is_err());
    assert!(id(&Value::Int(0)).is_err());
    assert!(ids(&Value::list([Value::Int(1), Value::unicode("bad")])).is_err());
    assert!(boolean(&Value::Int(2)).is_err());
}

#[test]
fn accepts_none_contact_message_and_rejects_nontext() {
    let mut args = [Value::Int(123), Value::Float(0.0), Value::Bool(false), Value::Bool(false), Value::None];
    assert_eq!(parse_contact(&args, false).ok().unwrap().message, "");
    assert_eq!(parse_contact(&args, true).ok().unwrap().message, "");
    args[4] = Value::Int(1);
    assert!(parse_contact(&args, false).is_err());
    assert!(parse_contact(&args, true).is_err());
}

#[test]
fn notification_payload_preserves_text() {
    let message = "\u{5f15}\u{53f7}\" slash\\ newline\n";
    let data: serde_json::Value = serde_json::from_str(&payload(-5.0, message)).unwrap();
    assert_eq!(data["message"], message);
    assert_eq!(data["level"], -5.0);
}

#[test]
fn contact_list_has_client_columns_and_values() {
    let result = contact_list(vec![dao::Contact { contact_id: 42, relationship: -2.5, in_watchlist: true, label_mask: 7 }], vec![43]);
    let Value::Instance(_, state) = result else { panic!("expected KeyVal"); };
    let Value::Instance(_, addresses) = state.get("addresses").unwrap() else { panic!("expected rowset"); };
    assert_eq!(addresses.get("header"), Some(&Value::list([Value::str("contactID"), Value::str("inWatchlist"), Value::str("relationshipID"), Value::str("labelMask")])));
    assert_eq!(addresses.get("lines"), Some(&Value::list([Value::list([Value::Int(42), Value::Bool(true), Value::Float(-2.5), Value::Int(7)])])));
    let Value::Instance(_, blocked) = state.get("blocked").unwrap() else { panic!("expected rowset"); };
    assert_eq!(blocked.get("header"), Some(&Value::list([Value::str("senderID")])));
    assert_eq!(blocked.get("lines"), Some(&Value::list([Value::list([Value::Int(43)])])));
}
