//! Validated accounting entry definitions from the native SDE, loaded once for
//! eve/client/script/ui/services/accountsvc.py and its entrytypes catalogue.
//! Missing or malformed definitions are rejected rather than synthesized.
use crate::db::Db;

pub(super) async fn load(db: &Db) -> anyhow::Result<infinity_sde::accounting::Accounting> {
    infinity_sde::accounting::Accounting::from_rows(infinity_storage::dao::sde::accounting::load(db).await?)
}
