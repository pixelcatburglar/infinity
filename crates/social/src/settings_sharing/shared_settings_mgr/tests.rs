use super::*;

#[test]
fn required_shapes_accept_client_sequences_and_reject_bad_entries() {
    let filter = Value::dict([("filter", Value::tuple([Value::unicode("\u{6837}\u{672c}"), Value::Int(1), Value::list([Value::tuple([Value::Int(1), Value::Int(2), Value::str("x")])])]))]);
    assert!(valid_shape(ITEMS, &filter));
    assert!(!valid_shape(BROADCAST, &filter));
    for color in [Value::None, Value::list([Value::Float(0.5), Value::Int(1), Value::Float(0.0)])] {
        let broadcast = Value::dict([("broadcastSettings", Value::list([Value::tuple([Value::str("special"), Value::Bool(false), color])]))]);
        assert!(valid_shape(BROADCAST, &broadcast));
    }
    for color in [Value::str("red"), Value::list([Value::Int(1)]), Value::list([Value::Int(1), Value::Int(2), Value::Int(3), Value::Int(4)]), Value::list([Value::Int(1), Value::str("x"), Value::Int(3)]), Value::list([Value::Float(f64::INFINITY), Value::Int(2), Value::Int(3)])] {
        let bad = Value::dict([("broadcastSettings", Value::list([Value::tuple([Value::Int(1), Value::Bool(true), color])]))]);
        assert!(!valid_shape(BROADCAST, &bad));
    }
    let bad = Value::dict([("broadcastSettings", Value::list([Value::tuple([Value::Int(1), Value::Int(1), Value::None])]))]);
    assert!(!valid_shape(BROADCAST, &bad));
    for condition in [Value::tuple([Value::str("kind"), Value::Int(2), Value::Bool(true)]), Value::tuple([Value::Int(1), Value::None, Value::Bool(true)])] {
        let bad = Value::dict([("filter", Value::tuple([Value::str("name"), Value::Int(1), Value::list([condition])]))]);
        assert!(!valid_shape(ITEMS, &bad));
    }
    let bad_mode = Value::dict([("filter", Value::tuple([Value::str("name"), Value::Bool(true), Value::list([])]))]);
    assert!(!valid_shape(ITEMS, &bad_mode));
}