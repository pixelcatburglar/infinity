//! Missing-package rejection through the real PostgreSQL transaction executor.
//! Other publication, fencing and managed-rollback scenarios remain server fixtures.
use super::*;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn activation_without_package_is_rejected() {
    let url = std::env::var("INFINITY_TEST_DATABASE_URL").unwrap();
    let (mut client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move { connection.await.unwrap(); });
    let namespace = format!("activation-missing-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let a = PackageRow { namespace, version: "a".into(), schema_version: 1, compiler_identity: "test".into(), fingerprint: vec![1; 32] };
    let now = infinity_core::time::filetime_now();
    let tx = client.transaction().await.unwrap();
    assert!(append_if_changed(&tx, &a, now).await.is_err());
    tx.rollback().await.unwrap();
    drop(client);
    driver.await.unwrap();
}
