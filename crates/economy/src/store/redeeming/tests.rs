use super::*;
use infinity_service::values::keyval;
#[test]
fn token_keys_roundtrip() {
    let keys = Value::list([
        Value::tuple([Value::Int(1), Value::None]),
        Value::list([Value::Int(2), Value::None]),
        Value::dict([("tokenID", Value::Int(3))]),
        keyval([("tokenID", Value::Int(4))]),
    ]);
    let keys = marshal::loads(&marshal::dumps(&keys)).unwrap();
    assert_eq!(token_ids(Some(&keys)), vec![1, 2, 3, 4]);
    let error = redeem_error(4);
    assert_eq!(marshal::loads(&marshal::dumps(&error)).unwrap(), error);
    assert_eq!(error.items().unwrap()[1], infinity_service::values::user_error(messages::MSG_CUSTOM_NOTIFY, vec![("notify".into(), Value::unicode(messages::store::REDEEM_FAILED))]));
}

