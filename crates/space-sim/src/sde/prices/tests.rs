use infinity_sde::prices::Prices;
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn startup_upsert_retains_unlisted_prices() {
    let (mut client, connection) = crate::tests::database::test_database().to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move { connection.await.unwrap(); });
    let tx = client.transaction().await.unwrap();
    let (legacy, upserted) = (-420_000_001_i32, -420_000_002_i32);
    tx.execute("INSERT INTO game.retail_prices (type_id, average, adjusted) VALUES ($1, $2, $3)", &[&legacy, &-5.5_f64, &-2.25_f64]).await.unwrap();
    infinity_storage::dao::market::startup::retail_prices(&tx, &[upserted], &[1.0], &[2.0]).await.unwrap();
    infinity_storage::dao::market::startup::retail_prices(&tx, &[upserted], &[123.5], &[67.25]).await.unwrap();
    let prices = Prices::from_rows(infinity_storage::dao::sde::prices::load(&tx).await.unwrap());
    // The unlisted legacy row survives the upsert; both negative fixture IDs are
    // absent from the SDE yet returned, so the loader applies no type filter.
    assert_eq!(prices.get(legacy).map(|p| (p.average, p.adjusted)), Some((-5.5, -2.25)));
    assert_eq!(prices.get(upserted).map(|p| (p.average, p.adjusted)), Some((123.5, 67.25)));
    tx.rollback().await.unwrap();
    drop(client);
    driver.await.unwrap();
}
