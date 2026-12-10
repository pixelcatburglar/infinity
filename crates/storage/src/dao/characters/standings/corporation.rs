//! Current corporation members' raw NPC contributions, never diplomatic contacts.
//! Mirrors standingMgr corporation queries over characters, employment_history,
//! corporations and standings. Qualification and aggregation remain with the caller.
use crate::{Error, Executor};

pub struct Contribution {
    pub owner_id: i64,
    pub from_id: i64,
    pub standing: f64,
    pub joined_at: i64,
}
impl Contribution {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { owner_id: row.get("owner_id"), from_id: row.get("from_id"), standing: row.get("standing"), joined_at: row.get("joined_at") }
    }
}

/// A single statement observes membership and values together. The most recent
/// admission to the current corporation starts a new continuous membership;
/// characters with no employment entry retain their original creation date.
pub async fn contributions(ex: &(impl Executor + ?Sized), corporation: i64, from: Option<i64>) -> Result<Vec<Contribution>, Error> {
    use infinity_core::consts::{FILETIME_SECOND, FILETIME_UNIX_EPOCH};
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("SELECT ch.character_id AS owner_id, s.from_id, s.standing,
        COALESCE(e.start_date, (extract(epoch FROM ch.created_at) * $3::bigint)::bigint + $4::bigint) AS joined_at
        {}
        JOIN game.standings s ON s.char_id=ch.character_id
        LEFT JOIN LATERAL (SELECT h.start_date FROM game.employment_history h
            WHERE h.char_id=ch.character_id AND h.corporation_id=ch.corporation_id
            ORDER BY h.start_date DESC LIMIT 1) e ON true
        WHERE ch.corporation_id=$1 AND co.corporation_id IS NOT NULL AND NOT ch.deleted
            AND ($2::bigint IS NULL OR s.from_id=$2)
        ORDER BY s.from_id, ch.character_id",
        crate::dao::characters::roles::CURRENT_CORPORATION_JOIN_SQL));
    Ok(ex.query(SQL.as_str(), &[&corporation, &from, &FILETIME_SECOND, &FILETIME_UNIX_EPOCH]).await?
        .iter().map(Contribution::from_row).collect())
}
