
//! Real native projection checks. The tuple projection is test-local across the crate boundary;
//! the lower parser's private test helper is not a production export.
use infinity_sde::dbuff::{Dbuffs, DbuffCollection};
use infinity_core::consts::dogma::operations::*;

fn modifiers(c: &DbuffCollection) -> Vec<(&str, i32, i32, Option<i32>, Option<i32>)> {
    c.modifiers.iter().map(|m| (m.modifier.func.as_str(), m.modifier.op, m.modifier.modified, m.modifier.group, m.modifier.skill)).collect()
}
#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to a dedicated initialized database"]
async fn loads_native_collections_and_expedition_selectors() {
    let (mut client, connection) = crate::tests::database::test_database().to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move { connection.await.unwrap(); });
    let tx = client.transaction().await.unwrap();
    let dbuffs = Dbuffs::from_rows(infinity_storage::dao::sde::dbuff::load(&tx).await.unwrap(), super::BINDING_BYTES).unwrap();
    assert_eq!(modifiers(dbuffs.get(2464).unwrap()), [("LocationRequiredSkillModifier", OP_POST_PERCENT, 6118, None, Some(3412))]);
    assert_eq!(modifiers(dbuffs.get(2465).unwrap()), [("ItemModifier", OP_POST_PERCENT, 5796, None, None), ("LocationGroupModifier", OP_POST_PERCENT, 54, Some(538), None), ("LocationGroupModifier", OP_POST_PERCENT, 54, Some(1122), None)]);
    assert_eq!(modifiers(dbuffs.get(2466).unwrap()), [("LocationRequiredSkillModifier", OP_POST_PERCENT, 6119, None, Some(3412))]);
    assert_eq!(modifiers(dbuffs.get(2468).unwrap()), [("LocationGroupModifier", OP_MOD_ADD, 1909, Some(538), None)]);
    assert_eq!(modifiers(dbuffs.get(2481).unwrap()), [("LocationRequiredSkillModifier", OP_POST_PERCENT, 73, None, Some(25863))]);
    tx.rollback().await.unwrap();
    drop(client);
    driver.await.unwrap();
}
