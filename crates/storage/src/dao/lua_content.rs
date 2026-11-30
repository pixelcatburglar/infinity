//! Immutable authored Lua package identities; payloads belong to deployment content packs.
use crate::Executor;

pub mod activations;

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PackageRow {
    pub namespace: String,
    pub version: String,
    pub schema_version: i32,
    pub compiler_identity: String,
    pub fingerprint: Vec<u8>,
}
impl PackageRow {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { namespace: row.get("namespace"), version: row.get("version"), schema_version: row.get("schema_version"), compiler_identity: row.get("compiler_identity"), fingerprint: row.get("fingerprint") }
    }
}
pub async fn load(ex: &(impl Executor + ?Sized), namespace: &str, version: &str) -> Result<Option<PackageRow>, crate::Error> {
    Ok(ex.query_opt("SELECT namespace, version, schema_version, compiler_identity, fingerprint FROM game.lua_content_versions WHERE namespace = $1 AND version = $2", &[&namespace, &version]).await?.map(|row| PackageRow::from_row(&row)))
}

/// Whole-table read used once by the startup catalogue, ordered by
/// (namespace, version) so callers may rely on deterministic key order.
pub async fn load_all(ex: &(impl Executor + ?Sized)) -> Result<Vec<PackageRow>, crate::Error> {
    if ex.query_opt("SELECT 1 AS legacy FROM information_schema.columns WHERE table_schema = 'game' AND table_name = 'lua_content_versions' AND column_name IN ('registration', 'source', 'data') LIMIT 1", &[]).await?.is_some() {
        return Err(crate::Error::Progress(anyhow::anyhow!("Legacy Lua payload schema requires authenticated export/cutover: stop old server, back up database, run python3 scripts/lua-content-pack.py --pack-dir <content-pack> --cutover (see docs/setup.md)")));
    }
    Ok(ex.query("SELECT namespace, version, schema_version, compiler_identity, fingerprint FROM game.lua_content_versions ORDER BY namespace, version", &[]).await?.iter().map(PackageRow::from_row).collect())
}
pub async fn store(ex: &(impl Executor + ?Sized), row: &PackageRow) -> Result<bool, crate::Error> {
    ex.execute("INSERT INTO game.lua_content_versions (namespace, version, schema_version, compiler_identity, fingerprint) VALUES ($1,$2,$3,$4,$5) ON CONFLICT (namespace, version) DO NOTHING", &[&row.namespace, &row.version, &row.schema_version, &row.compiler_identity, &row.fingerprint]).await?;
    Ok(load(ex, &row.namespace, &row.version).await?.as_ref() == Some(row))
}
