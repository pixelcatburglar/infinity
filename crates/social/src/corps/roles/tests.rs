//! Corporation rowset decoding regressions.
use super as roles;
use marshal::Value;
#[test]
fn member_rowset_respects_reordered_headers_and_zero() {
    let value = Value::instance("util.Rowset", [
        ("header", Value::list([Value::str("rolesAtHQ"), Value::str("characterID"), Value::str("titleMask")])),
        ("lines", Value::list([Value::list([Value::Int(0), Value::Int(42), Value::Int(0)])])),
    ]);
    let rows = roles::member_rowset(Some(&value)).unwrap();
    assert_eq!(rows[0][0], Value::Int(42));
    assert_eq!(rows[0][6], Value::Int(0));
    assert_eq!(rows[0][13], Value::Int(0));
    assert_eq!(rows[0][4], Value::None);
}
