//! Client KeyVal, rowset and inventory descriptor construction. Sources are caller-provided values.
use marshal::{Value, DbRowDescriptor, DbType};

/// Read a field from a client `utillib.KeyVal` (or dict).
pub fn value_field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Instance(_, state) => state.get(name),
        _ => v.get(name),
    }
}

/// `utillib.KeyVal(**kw)`: attribute-access record.
pub fn keyval<K: AsRef<[u8]>>(fields: impl IntoIterator<Item = (K, Value)>) -> Value {
    Value::instance("utillib.KeyVal", fields)
}

/// `carbon.common.script.sys.row.Row` with the supplied header and list-valued line.
pub fn row(header: Value, line: Vec<Value>) -> Value {
    Value::instance("carbon.common.script.sys.row.Row", [("header", header), ("line", Value::List(line))])
}

/// `eve.common.script.sys.rowset.Rowset(header, lines)` (old-style instance, plain __dict__).
pub fn rowset(header: &[&str], lines: Vec<Vec<Value>>) -> Value {
    Value::instance(
        "eve.common.script.sys.rowset.Rowset",
        [
            ("header", Value::list(header.iter().map(|h| Value::str(*h)))),
            ("lines", Value::List(lines.into_iter().map(Value::List).collect())),
            ("RowClass", Value::global("carbon.common.script.sys.row.Row")),
        ],
    )
}

/// `dbutil.CRowset(header, rows)`: a list of `blue.DBRow`s sharing `header`.
pub fn crowset(header: &DbRowDescriptor, rows: Vec<Value>) -> Value {
    Value::reduce("carbon.common.script.sys.crowset.CRowset", vec![header.to_value(), Value::List(rows)], None)
}

/// Columns of an inventory row (invbroker.GetItemDescriptor).
/// Category IDs use I4 because real SDE categories can exceed the I1 range.
pub fn item_descriptor() -> DbRowDescriptor {
    DbRowDescriptor::new([
        ("itemID", DbType::I8),
        ("typeID", DbType::I4),
        ("ownerID", DbType::I4),
        ("locationID", DbType::I8),
        ("flagID", DbType::I2),
        ("quantity", DbType::I8),
        ("groupID", DbType::I2),
        ("categoryID", DbType::I4),
        ("customInfo", DbType::Str),
    ])
    .with_virtual([("stacksize", "eve.common.script.sys.eveCfg.StackSize"), ("singleton", "eve.common.script.sys.eveCfg.Singleton")])
}

/// `eveexceptions.UserError(msg, dict)` as BaseException.__reduce__ marshals it.
pub fn user_error(msg: &str, dict: Vec<(String, Value)>) -> Value {
    let d = Value::Dict(dict.into_iter().map(|(k, v)| (Value::str(k), v)).collect());
    Value::Reduce {
        data: Box::new(Value::tuple([
            Value::global("eveexceptions.UserError"),
            Value::tuple([Value::str(msg), d.clone()]),
            Value::dict([("msg", Value::str(msg)), ("dict", d)]),
        ])),
        list: vec![],
        dict: vec![],
    }
}
