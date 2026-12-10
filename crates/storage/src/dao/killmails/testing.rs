//! Shared fixture cleanup, available only with the non-default test-support feature.
//! Never deletes by corporation: both the recorded source and report must match.
use crate::Executor;

pub async fn delete_for_source(ex: &(impl Executor + ?Sized), source: i64, killmail: i64) -> Result<u64, crate::Error> {
    ex.execute("DELETE FROM game.killmails WHERE victim_item_id=$1 AND kill_id=$2", &[&source, &killmail]).await
}
