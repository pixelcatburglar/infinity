
use infinity_economy::wallets::*;
use infinity_core::isk::IskAmount;
use infinity_service::call::{db_err, CallError};
use crate::db::outbox::Outbox;
#[tokio::test]
#[ignore = "requires a dedicated test database with SDE"]
async fn large_personal_owner_uses_personal_wallet() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let location = crate::services::tests::fixture::default_location(crate::tests::shared_sde(&db).await.as_ref());
    let _economy = infinity_economy::market::lock().await;
    let character = 1_500_000_123_i64;
    let result: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
        crate::services::tests::fixture::create_with_character_id(tx, character, location).await?;
        tx.execute("UPDATE game.characters SET balance=100 WHERE character_id=$1", &[&character]).await.map_err(db_err)?;
        let owner = ownership::FinancialOwner::cash(character);
        ownership::debit(tx, outbox, owner, IskAmount::from_cents(2_500).unwrap()).await?;
        let after_debit = balance(tx, character).await?;
        ownership::credit(tx, outbox, owner, IskAmount::from_cents(1_000).unwrap()).await?;
        let wallets: i64 = tx.query_one("SELECT count(*) AS count FROM game.corp_wallets WHERE corporation_id = $1", &[&character]).await.map_err(db_err)?.get("count");
        if after_debit != IskAmount::from_cents(7_500).unwrap() || balance(tx, character).await? != IskAmount::from_cents(8_500).unwrap() || wallets != 0 {
            return Err(CallError::Internal(anyhow::anyhow!("owner wallet facts differed")));
        }
        Err(CallError::Internal(anyhow::anyhow!("owner fixture rollback")))
    }), |(), _| async { unreachable!("rolled-back owner fixture must not dispatch") }).await;
    let Err(CallError::Internal(error)) = result else { panic!("owner fixture must roll back") };
    assert_eq!(error.to_string(), "owner fixture rollback");
    assert!(db.query_opt("SELECT character_id FROM game.characters WHERE character_id = $1", &[&character]).await.unwrap().is_none());
}
