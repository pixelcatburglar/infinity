//! Concurrent startup loading of referenced native English and Chinese text.
//! No direct client mirror; ordered text lookup belongs to `infinity_sde`.
//! Other languages and unreferenced text are not loaded here.

use {infinity_storage::dao, crate::db::Db};
use infinity_sde::localization::Localization;

pub(super) async fn load(db: &Db) -> anyhow::Result<Localization> {
    let (english, chinese, labels) = tokio::try_join!(dao::sde::localization::english(db), dao::sde::localization::chinese(db), dao::sde::localization::labels(db))?;
    Ok(Localization::from_rows(english, chinese).with_labels(labels))
}
