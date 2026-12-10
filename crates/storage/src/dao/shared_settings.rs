//! Persistence for forwardable shared-setting snapshots in `game.shared_setting_links`.
//! This DAO has no direct client mirror: `sharedSettings/util.py:GetDataFromSettingKey`
//! consumes the service result. It performs full-key lookup but applies no access
//! policy; overview links share the allocator, not the shared-setting namespace.
//! Mutation and revocation are not implemented.
use crate::Executor;
use tokio_postgres::Row;

#[derive(Clone, Copy)]
pub enum Namespace { Shared(i32), Overview }
impl Namespace {
    fn columns(self) -> (&'static str, Option<i32>) {
        match self { Self::Shared(kind) => ("shared", Some(kind)), Self::Overview => ("overview", None) }
    }
}

pub struct NewLink<'a> {
    pub namespace: Namespace,
    pub hash_value: &'a str,
    pub payload: &'a str,
    pub creator_user_id: i64,
}
pub struct StoredLink { pub sq_id: i64 }
impl StoredLink { fn from_row(row: &Row) -> Self { Self { sq_id: row.get("sq_id") } } }
pub struct StoredPayload { pub payload: String }
impl StoredPayload { fn from_row(row: &Row) -> Self { Self { payload: row.get("payload") } } }
pub struct LinkKey<'a> { pub sq_id: i64, pub hash_value: &'a str, pub namespace: Namespace }

pub async fn insert(ex: &(impl Executor + ?Sized), new: &NewLink<'_>) -> Result<StoredLink, crate::Error> {
    let (kind, setting_type_id) = new.namespace.columns();
    let row = ex.query_one("INSERT INTO game.shared_setting_links (kind, setting_type_id, hash_value, payload, creator_user_id) VALUES ($1, $2, $3, $4, $5) RETURNING sq_id", &[&kind, &setting_type_id, &new.hash_value, &new.payload, &new.creator_user_id]).await?;
    Ok(StoredLink::from_row(&row))
}

pub async fn get(ex: &(impl Executor + ?Sized), key: &LinkKey<'_>) -> Result<Option<StoredPayload>, crate::Error> {
    let (kind, setting_type_id) = key.namespace.columns();
    Ok(ex.query_opt("SELECT payload FROM game.shared_setting_links WHERE sq_id = $1 AND kind = $2 AND hash_value = $3 AND setting_type_id IS NOT DISTINCT FROM $4", &[&key.sq_id, &kind, &key.hash_value, &setting_type_id]).await?.as_ref().map(StoredPayload::from_row))
}

