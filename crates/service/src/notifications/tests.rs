use super::*;

#[test]
fn attribute_change_preserves_sublocation_and_values() {
    let item = Value::tuple([Value::Int(30), Value::Int(27), Value::Int(55)]);
    let Value::Tuple(args) = attribute_change(20, item.clone(), 99, Value::Int(3), Value::Int(4)) else { panic!("expected attribute change tuple") };
    assert_eq!(args.len(), 8);
    assert_eq!(&args[..4], &[Value::str("OnModuleAttributeChange"), Value::Int(20), item, Value::Int(99)]);
    assert!(matches!(args[4], Value::Int(_)));
    assert_eq!(&args[5..], &[Value::Int(3), Value::Int(4), Value::None]);
}
