//! Alliance row capital is projected from the same committed policy as sovereignty reads.
use super::super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL"]
async fn alliance_row_uses_current_capital_policy() {
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let result: Result<(), CallError> = db.transaction(|tx, _: &mut ()| Box::pin(async move {
        let row = tx.query_one("INSERT INTO game.alliances (name, short_name, creator_corp_id, creator_char_id, created) VALUES (gen_random_uuid()::text, gen_random_uuid()::text, 1, 1, 1) RETURNING alliance_id", &[]).await.map_err(db_err)?;
        let alliance: i64 = row.get("alliance_id");
        let args = [Value::Int(alliance)];
        let call = Call { request: None, service: "allianceRegistry", method: "GetAlliancePublicInfo", args: &args, kwargs: &Value::None, bound: false, bind_params: None };
        let value = infinity_social::alliances::alliance_registry::public(tx, &call).await.expect("public alliance call")?;
        let Value::DbRow { descriptor, .. } = &value else { panic!("alliance row expected") };
        let header = marshal::DbRowDescriptor::from_value(descriptor).expect("alliance row descriptor");
        assert_eq!(header.get(&value, "currentCapital"), Some(Value::None));
        let mut policy = infinity_storage::dao::sovereignty::policy::lock(tx, alliance).await.map_err(db_err)?;
        policy.current_capital_system = Some(42);
        assert!(infinity_storage::dao::sovereignty::policy::replace(tx, policy.revision, &policy).await.map_err(db_err)?);
        let value = infinity_social::alliances::alliance_registry::public(tx, &call).await.expect("public alliance call")?;
        assert_eq!(header.get(&value, "currentCapital"), Some(Value::Int(42)));
        Err(CallError::Internal(anyhow::anyhow!("rollback test fixture")))
    }), |(), ()| async { Ok(()) }).await;
    assert!(matches!(result, Err(CallError::Internal(error)) if error.to_string() == "rollback test fixture"));
}
