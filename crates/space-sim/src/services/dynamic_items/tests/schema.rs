//! Deterministic first-install/repeat-start compatibility using the actual DDL.
//! Isolated schema rows model the old layout, not live item lifecycle state.
//! No game rows or persistent schema survive the rollback.
#[tokio::test]
#[ignore = "requires an initialized dedicated INFINITY_TEST_DATABASE_URL"]
async fn legacy_backfill_runs_only_when_disabled_column_is_absent() {
    let (mut client, connection) = tokio_postgres::connect(&crate::tests::database::test_database().url, tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move {connection.await.unwrap()});
    let tx = client.transaction().await.unwrap();
    tx.batch_execute("CREATE SCHEMA dynamic_item_schema_test; CREATE TABLE dynamic_item_schema_test.dynamic_items (item_id bigint PRIMARY KEY); CREATE TABLE dynamic_item_schema_test.item_attributes (item_id bigint, attribute_id integer, value double precision); INSERT INTO dynamic_item_schema_test.dynamic_items VALUES (1),(2),(3); INSERT INTO dynamic_item_schema_test.item_attributes VALUES (1,3,7),(2,3,0);").await.unwrap();
    let schema = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/sql/game_schema.sql"));
    let block = schema.split_once("-- dao/dynamic_items: copy legacy hull-damage visibility only when first adding the state.").unwrap().1
        .split_once("CREATE TABLE IF NOT EXISTS game.dynamic_item_modifiers").unwrap().0
        .replace("game.", "dynamic_item_schema_test.").replace("table_schema = 'game'", "table_schema = 'dynamic_item_schema_test'");
    tx.batch_execute(&block).await.unwrap();
    let states = |rows: Vec<tokio_postgres::Row>| rows.into_iter().map(|r| (r.get::<_,i64>("item_id"),r.get::<_,bool>("mutation_disabled"))).collect::<Vec<_>>();
    let query = "SELECT item_id,mutation_disabled FROM dynamic_item_schema_test.dynamic_items ORDER BY item_id";
    assert_eq!(states(tx.query(query,&[]).await.unwrap()),vec![(1,true),(2,false),(3,false)]);
    // Only legacy hull facts change between starts. An already-installed state
    // must no longer follow hull damage in either direction.
    tx.batch_execute("UPDATE dynamic_item_schema_test.item_attributes SET value=0 WHERE item_id=1; UPDATE dynamic_item_schema_test.item_attributes SET value=9 WHERE item_id=2; INSERT INTO dynamic_item_schema_test.dynamic_items (item_id) VALUES (4);").await.unwrap();
    tx.batch_execute(&block).await.unwrap();
    tx.batch_execute(&block).await.unwrap();
    assert_eq!(states(tx.query(query,&[]).await.unwrap()),vec![(1,true),(2,false),(3,false),(4,false)]);
    let column = tx.query_one("SELECT is_nullable,column_default FROM information_schema.columns WHERE table_schema='dynamic_item_schema_test' AND table_name='dynamic_items' AND column_name='mutation_disabled'",&[]).await.unwrap();
    assert_eq!(column.get::<_,String>("is_nullable"),"NO");
    assert_eq!(column.get::<_,String>("column_default"),"false");
    tx.rollback().await.unwrap();drop(client);driver.await.unwrap();
}
