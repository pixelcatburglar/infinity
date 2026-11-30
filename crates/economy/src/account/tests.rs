use super::*;
mod exact_amounts;
#[test]
fn journal_wire_fields_and_dates() {
    let row = journal_row(Row { transaction_id: 1, date: 2, entry_type_id: 2, owner1: 3, owner2: 4, reference_id: 5, amount: IskAmount::from_cents(-600).unwrap(), balance: "7.00".into(), description: "actual".into() }, personal_client_cap()).unwrap();
    let decoded = marshal::loads(&marshal::dumps(&row)).unwrap();
    for (name, expected) in [("transactionID", Value::Int(1)), ("transactionDate", Value::Int(2)), ("entryTypeID", Value::Int(2)), ("ownerID1", Value::Int(3)), ("ownerID2", Value::Int(4)), ("referenceID", Value::Int(5)), ("amount", Value::Float(-6.0)), ("balance", Value::Float(7.0)), ("description", Value::unicode("actual"))] {
        assert_eq!(infinity_service::values::value_field(&decoded, name), Some(&expected));
    }
    assert!(matches!(period(Some(&Value::None), Some(&Value::None)), Ok(Period::Since(_))));
    for (year, month) in [(Value::None, Value::Int(2)), (Value::Int(2024), Value::None), (Value::Int(1600), Value::Int(1)), (Value::Int(10000), Value::Int(1)), (Value::Int(2024), Value::Int(13)), (Value::str("2024"), Value::Int(2))] {
        assert!(period(Some(&year), Some(&month)).is_err());
    }
    assert!(matches!(period(Some(&Value::Int(2024)), Some(&Value::Int(2))), Ok(Period::Month { year: 2024, month: 2 })));
}
