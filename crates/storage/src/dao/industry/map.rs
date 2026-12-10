//! Galaxy-wide industry starts for the map's 24-hour jobs filters.
//! Mirrors `mapFilterJobs24Hours.py`, `starModeHandler.py` and
//! `mapViewColorHandler.py`; reads only `game.industry_jobs`.
//! Counts retained job rows, not runs, without owner or status filtering.
use crate::Executor;
use tokio_postgres::Row;

pub struct Starts {
    pub solar_system_id: i64,
    pub no_of_jobs: i64,
}

impl Starts {
    fn from_row(row: &Row) -> Self {
        Self { solar_system_id: row.get("solar_system_id"), no_of_jobs: row.get("no_of_jobs") }
    }
}

/// Both endpoints are inclusive and supplied from one caller clock sample.
pub async fn starts(
    ex: &(impl Executor + ?Sized), cutoff: i64, now: i64, activity: Option<i32>,
) -> Result<Vec<Starts>, crate::Error> {
    Ok(ex.query(
        "SELECT solar_system_id, COUNT(*)::bigint AS no_of_jobs
         FROM game.industry_jobs
         WHERE start_date BETWEEN $1 AND $2 AND ($3::integer IS NULL OR activity_id = $3)
         GROUP BY solar_system_id ORDER BY solar_system_id",
        &[&cutoff, &now, &activity],
    ).await?.iter().map(Starts::from_row).collect())
}

#[cfg(test)]
mod tests;
