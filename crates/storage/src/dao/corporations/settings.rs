//! Corporation mail settings used by registry and the shared send transaction.
//! Mirrors base_corporation.DoesCorpRestrictCorpMails; game.corporations is authoritative.
//! Caller owns authorization, admission locks, transaction and notifications.
use crate::{Executor, Error};
struct MailRestriction { restricted: bool }
impl MailRestriction {
    fn from_row(row: &tokio_postgres::Row) -> Self { Self { restricted: row.get("restrict_corp_mail") } }
}
pub async fn mail_restriction(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Option<bool>, Error> {
    Ok(ex.query_opt("SELECT restrict_corp_mail FROM game.corporations WHERE corporation_id = $1 AND NOT deleted", &[&corporation]).await?.as_ref().map(MailRestriction::from_row).map(|row| row.restricted))
}
pub async fn set_mail_restriction(ex: &(impl Executor + ?Sized), corporation: i64, restricted: bool) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.corporations SET restrict_corp_mail = $2 WHERE corporation_id = $1 AND NOT deleted", &[&corporation, &restricted]).await? == 1)
}
