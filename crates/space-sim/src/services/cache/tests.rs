use marshal::Value;
use crate::services::settings_sharing::overview_tests::capture::{Capture, Step};

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn root_dispatch_returns_configured_version_without_character() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db, 0).await;
    let mut config = (*client.cfg).clone();
    config.server.boot_version = 42.125;
    config.server.boot_build = 987654;
    client.cfg = std::sync::Arc::new(config);
    client.session.apply(vec![("charid", Value::None)]);
    let expected = Value::tuple([Value::Float(42.125), Value::Int(987654)]);
    let step = Step { id: "configured-version", service: "cache", method: "GetServerVersionAndBuild", args: vec![], expected: expected.clone(), coverage: "version", overview_data: None };
    let mut capture = Capture::new("version");
    capture.freeze(&client, &step);
    let value = capture.rpc(&mut client, &step).await.unwrap();
    assert_eq!(marshal::loads(&marshal::dumps(&value)).unwrap(), expected);
    for (args, kwargs) in [(vec![Value::None], Value::None), (vec![], Value::dict([("unexpected", Value::Bool(true))]))] {
        let call = infinity_service::call::Call { request: None, service: "cache", method: "GetServerVersionAndBuild", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
        assert!(matches!(crate::services::dispatch(&mut client, &call).await, Err(infinity_service::call::CallError::User { .. })));
    }
}
