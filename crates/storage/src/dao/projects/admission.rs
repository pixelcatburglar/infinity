//! Transaction-scoped immutable corporation and actor source admission.
//! Corporation keys retain their identities. The complete corporation/actor
//! union is deduplicated and sorted by the actual signed PostgreSQL key before
//! any lock, so collisions serialize safely. Namespace fences precede admission.
use crate::{Executor, Error};

async fn lock(ex: &(impl Executor + ?Sized), corporations: &[i64], actors: &[i64], exclusive: bool) -> Result<(), Error> {
    if corporations.is_empty() && actors.is_empty() { return Ok(()); }
    let rows = ex.query("SELECT DISTINCT admission_key FROM (SELECT hashtextextended('corporation-project-source:' || corporation::text, 0) AS admission_key FROM unnest($1::bigint[]) AS corporation UNION ALL SELECT hashtextextended('corporation-project-source-actor:' || actor::text, 0) AS admission_key FROM unnest($2::bigint[]) AS actor) AS scope ORDER BY admission_key", &[&corporations, &actors]).await?;
    for row in rows {
        let key: i64 = row.get("admission_key");
        if exclusive {
            ex.query("SELECT pg_advisory_xact_lock($1)", &[&key]).await?;
        } else {
            ex.query("SELECT pg_advisory_xact_lock_shared($1)", &[&key]).await?;
        }
    }
    Ok(())
}
/// Before the producer's first conflicting domain statement, held through journal COMMIT.
pub async fn source(ex: &(impl Executor + ?Sized), corporations: &[i64], actors: &[i64]) -> Result<(), Error> {
    lock(ex, corporations, actors, false).await
}
/// Every terminal holds the canonical economy guard before exclusive admission.
pub async fn terminal(ex: &(impl Executor + ?Sized), corporations: &[i64], actors: &[i64]) -> Result<(), Error> {
    lock(ex, corporations, actors, true).await
}
