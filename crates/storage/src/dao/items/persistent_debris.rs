//! Persistent loss-debris lifecycle rows in `game.persistent_debris`: the
//! original source ship, the historical kill report association, the root
//! kind and the absolute first-lethal expiry. The physical root and its
//! contents stay in `game.items`; the row dies with its root through the
//! item cascade and stores no owner/corporation/fleet/abandoned copy; the
//! loot-rights row is the only sharing authority for containers; a corpse is
//! a public physical pickup. Transactions, refusals, notifications, scheduler
//! jobs and World are caller concerns.

use crate::Executor;
use crate::Error;
use tokio_postgres::Row;

/// Which physical form the root takes; a salvage replacement keeps the same
/// source and deadline under `ResidualCan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebrisKind {
    Wreck,
    ResidualCan,
    Corpse,
}
impl DebrisKind {
    fn encode(self) -> &'static str {
        match self {
            Self::Wreck => "wreck",
            Self::ResidualCan => "residual_can",
            Self::Corpse => "corpse",
        }
    }
    fn decode(value: &str) -> Result<Self, Error> {
        match value {
            "wreck" => Ok(Self::Wreck),
            "residual_can" => Ok(Self::ResidualCan),
            "corpse" => Ok(Self::Corpse),
            other => Err(Error::Progress(anyhow::anyhow!("persistent debris kind {other} is out of range"))),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DebrisMeta {
    pub root: i64,
    pub source_ship_id: i64,
    pub killmail_id: Option<i64>,
    pub kind: DebrisKind,
    pub created_at: i64,
    pub expires_at: i64,
}
impl DebrisMeta {
    fn from_row(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            root: row.get("root_item_id"),
            source_ship_id: row.get("source_ship_id"),
            killmail_id: row.get("killmail_id"),
            kind: DebrisKind::decode(row.get("kind"))?,
            created_at: row.get("created_at"),
            expires_at: row.get("expires_at"),
        })
    }
}

const SELECT: &str = "SELECT root_item_id, source_ship_id, killmail_id, kind, created_at, expires_at FROM game.persistent_debris";

/// Insert the lifecycle row the loss transaction built; a duplicate root is
/// an error because the root item is never reused.
pub async fn insert(ex: &(impl Executor + ?Sized), meta: &DebrisMeta) -> Result<(), Error> {
    ex.execute(
        "INSERT INTO game.persistent_debris (root_item_id, source_ship_id, killmail_id, kind, created_at, expires_at) VALUES ($1,$2,$3,$4,$5,$6)",
        &[&meta.root, &meta.source_ship_id, &meta.killmail_id, &meta.kind.encode(), &meta.created_at, &meta.expires_at],
    ).await?;
    Ok(())
}

/// The lifecycle row of one root, locked for the caller's transaction.
pub async fn get_for_update(ex: &(impl Executor + ?Sized), root: i64) -> Result<Option<DebrisMeta>, Error> {
    ex.query_opt(&format!("{SELECT} WHERE root_item_id = $1 FOR UPDATE"), &[&root]).await?
        .map(|row| DebrisMeta::from_row(&row)).transpose()
}

/// The lifecycle row of one root without a lock.
pub async fn get(ex: &(impl Executor + ?Sized), root: i64) -> Result<Option<DebrisMeta>, Error> {
    ex.query_opt(&format!("{SELECT} WHERE root_item_id = $1"), &[&root]).await?
        .map(|row| DebrisMeta::from_row(&row)).transpose()
}

/// Current root for an original loss, including a salvage replacement.
pub async fn by_source(ex: &(impl Executor + ?Sized), source: i64) -> Result<Option<DebrisMeta>, Error> {
    ex.query_opt(&format!("{SELECT} WHERE source_ship_id = $1"), &[&source]).await?
        .map(|row| DebrisMeta::from_row(&row)).transpose()
}

/// The lifecycle rows of a root batch in one statement, keyed by root.
pub async fn by_roots(ex: &(impl Executor + ?Sized), roots: &[i64]) -> Result<std::collections::HashMap<i64, DebrisMeta>, Error> {
    let rows = ex.query(&format!("{SELECT} WHERE root_item_id = ANY($1)"), &[&roots]).await?;
    let mut metas = std::collections::HashMap::with_capacity(rows.len());
    for row in &rows {
        let meta = DebrisMeta::from_row(row)?;
        metas.insert(meta.root, meta);
    }
    Ok(metas)
}

/// Move the lifecycle row's root key to the verified salvage replacement and
/// mark it a residual container, preserving source, kill association and the
/// original absolute deadline. A missing row is an error: only loss-built
/// wreck roots are replaced this way.
pub async fn move_root(ex: &(impl Executor + ?Sized), old: i64, new: i64) -> Result<bool, Error> {
    Ok(ex.execute(
        "UPDATE game.persistent_debris SET root_item_id = $2, kind = $3 WHERE root_item_id = $1",
        &[&old, &new, &DebrisKind::ResidualCan.encode()],
    ).await? == 1)
}

/// Expiry-job identities of the roots inside one deleted closure; the caller
/// cancels each so ordinary trash and GM cleanup leave no deadline task.
pub async fn deadline_jobs(ex: &(impl Executor + ?Sized), closure: &[i64]) -> Result<Vec<i64>, Error> {
    Ok(ex.query("SELECT root_item_id FROM game.persistent_debris WHERE root_item_id = ANY($1)", &[&closure]).await?
        .iter().map(|row| row.get("root_item_id")).collect())
}

/// Retire a picked-up corpse without deleting the physical item. The root
/// item lock and destination postimage are the caller's authority.
pub async fn retire_corpse(ex: &(impl Executor + ?Sized), root: i64) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.persistent_debris WHERE root_item_id = $1 AND kind = 'corpse'", &[&root]).await? == 1)
}
