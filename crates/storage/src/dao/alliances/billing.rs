//! Immutable first-bill member baseline and subsequent ordered membership facts.
//! These snapshots are billing inputs, never a second membership authority.
//! Legacy employment rows have no event identity and are not replayed.
//! Uses game.alliances, game.corporations and game.alliance_history for the
//! alliance registry and bill consumers; there is no independent wire contract.
use crate::Executor;
use crate::Error;

pub struct Baseline { pub at: i64, pub members: Vec<i64>, pub event_floor: i64 }
impl Baseline {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { at: row.get("billing_baseline_at"), members: row.get("billing_member_ids"), event_floor: row.get("billing_event_floor") }
    }
}

pub async fn read(ex: &(impl Executor + ?Sized), alliance: i64) -> Result<Option<Baseline>, Error> {
    Ok(ex.query_opt("SELECT billing_baseline_at,billing_member_ids,billing_event_floor FROM game.alliances WHERE alliance_id=$1 AND billing_baseline_at IS NOT NULL", &[&alliance]).await?.map(|row| Baseline::from_row(&row)))
}

/// The caller holds alliance admission. Capture current members and the committed
/// event floor atomically with the first invoice, without rewriting employment.
pub async fn establish(ex: &(impl Executor + ?Sized), alliance: i64, at: i64) -> Result<Baseline, Error> {
    let row = ex.query_one("UPDATE game.alliances SET billing_baseline_at=$2, billing_member_ids=ARRAY(SELECT corporation_id FROM game.corporations WHERE alliance_id=$1 AND NOT deleted ORDER BY corporation_id), billing_event_floor=(SELECT COALESCE(MAX(event_id),0) FROM game.alliance_history) WHERE alliance_id=$1 AND billing_baseline_at IS NULL RETURNING billing_baseline_at,billing_member_ids,billing_event_floor", &[&alliance,&at]).await?;
    Ok(Baseline::from_row(&row))
}

/// Replay only new authority events on top of the fixed initial member set.
/// The floor never rolls forward on a delayed invoice: later events can already
/// exist at scan time without belonging to the period being billed.
pub async fn count_at(ex: &(impl Executor + ?Sized), alliance: i64, baseline: &Baseline, start: i64) -> Result<i64, Error> {
    if start < baseline.at { return Err(Error::Progress(anyhow::anyhow!("alliance billing period precedes its membership baseline"))); }
    let row = ex.query_one("WITH candidates AS (
        SELECT unnest($2::bigint[]) AS corporation_id
        UNION SELECT corporation_id FROM game.alliance_history WHERE alliance_id=$1 AND event_id>$3 AND effective_at<=$4
    ), latest AS (
        SELECT DISTINCT ON (h.corporation_id) h.corporation_id,h.alliance_id
        FROM game.alliance_history h JOIN candidates c USING(corporation_id)
        WHERE h.event_id>$3 AND h.effective_at<=$4
        ORDER BY h.corporation_id,h.effective_at DESC,h.event_id DESC
    ), members AS (
        SELECT member.corporation_id FROM unnest($2::bigint[]) AS member(corporation_id)
        WHERE NOT EXISTS(SELECT 1 FROM latest l WHERE l.corporation_id=member.corporation_id)
        UNION ALL SELECT corporation_id FROM latest WHERE alliance_id=$1
    ) SELECT COUNT(*)::bigint AS member_count FROM members", &[&alliance,&baseline.members,&baseline.event_floor,&start]).await?;
    Ok(row.get("member_count"))
}
