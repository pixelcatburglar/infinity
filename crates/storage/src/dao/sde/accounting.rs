//! Loads accounting entry names from sde_native.accountingentrytypes for the account
//! service mirrored by eve/client/script/ui/services/accountsvc.py and entrytypes.
//! This loader does not synthesize missing definitions.
use crate::Executor;

use infinity_sde::rows::accounting::EntryType;

fn from_row(row: &tokio_postgres::Row) -> Result<EntryType, crate::Error> {
    Ok(EntryType { id: row.try_get("id")?, name_id: row.try_get("name_id")? })
}
pub async fn load(ex:&(impl Executor + ?Sized))->Result<Vec<EntryType>,crate::Error> {
    let rows = ex.query("SELECT key::integer AS id, (data->>'entryTypeNameID')::integer AS name_id FROM sde_native.accountingentrytypes ORDER BY key::integer", &[]).await?;
    rows.iter().map(from_row).collect()
}
