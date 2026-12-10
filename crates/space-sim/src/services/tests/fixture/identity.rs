//! Exact database identities and create-new evidence for owned service fixtures.
//! Test-only callers supply their existing IDs and stage; this helper changes no
//! fixture allocation, cleanup policy or production protocol.
use infinity_storage::{Error, Executor};
use serde::{Deserialize, Serialize};
use std::{io::Write, path::Path};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::services) struct Database {
    pub name: String,
    pub oid: i64,
    pub server_address: Option<String>,
    pub server_port: Option<i32>,
}
impl Database {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { name: row.get("database"), oid: row.get("database_oid"),
            server_address: row.get("server_address"), server_port: row.get("server_port") }
    }
}
pub(in crate::services) async fn database(ex: &(impl Executor + ?Sized)) -> Result<Database, Error> {
    let row = ex.query_one("SELECT current_database() AS database, (SELECT oid::bigint FROM pg_database WHERE datname=current_database()) AS database_oid, inet_server_addr()::text AS server_address, inet_server_port() AS server_port", &[]).await?;
    Ok(Database::from_row(&row))
}
pub(in crate::services) async fn record(ex: &(impl Executor + ?Sized), path: &Path, stage: &str,
    ids: impl Serialize) -> Result<(), Error> {
    let identity = database(ex).await?;
    let evidence = serde_json::json!({ "stage":stage, "process_id":std::process::id(),
        "recorded_at":infinity_core::time::filetime_now(), "database":identity, "ids":ids });
    let bytes = serde_json::to_vec_pretty(&evidence).map_err(|error|Error::Progress(error.into()))?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)
        .map_err(|error|Error::Progress(error.into()))?;
    file.write_all(&bytes).and_then(|()|file.sync_all()).map_err(|error|Error::Progress(error.into()))
}
