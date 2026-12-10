//! Alliance capital policy persistence; appointment and cooldown decisions are caller-owned.
use crate::Executor;
#[derive(Clone,Debug,Default,PartialEq,Eq)]
pub struct PolicyRow {
    pub alliance_id:i64, pub current_capital_system:Option<i64>, pub last_capital_changed_at:Option<i64>,
    pub capital_lost_at:Option<i64>, pub capital_change_not_before:Option<i64>, pub revision:i64,
    pub pending_capital_system: Option<i64>, pub pending_capital_epoch: Option<i64>,
    pub pending_effective_at: Option<i64>, pub pending_content_version: Option<String>,
    pub current_prime_hour: Option<i64>, pub pending_prime_hour: Option<i64>,
    pub prime_valid_after: Option<i64>, pub prime_content_version: Option<String>,
}
impl PolicyRow {
    fn from_row(r:&tokio_postgres::Row)->Self {
        Self {
            alliance_id:r.get("alliance_id"), current_capital_system:r.get("current_capital_system"),
            last_capital_changed_at:r.get("last_capital_changed_at"), capital_lost_at:r.get("capital_lost_at"),
            capital_change_not_before:r.get("capital_change_not_before"), revision:r.get("revision"),
            pending_capital_system:r.get("pending_capital_system"), pending_capital_epoch:r.get("pending_capital_epoch"),
            pending_effective_at:r.get("pending_effective_at"), pending_content_version:r.get("pending_content_version"),
            current_prime_hour:r.get("current_prime_hour"), pending_prime_hour:r.get("pending_prime_hour"),
            prime_valid_after:r.get("prime_valid_after"), prime_content_version:r.get("prime_content_version"),
        }
    }
}
const COLS:&str="alliance_id,current_capital_system,last_capital_changed_at,capital_lost_at,capital_change_not_before,revision,pending_capital_system,pending_capital_epoch,pending_effective_at,pending_content_version,current_prime_hour,pending_prime_hour,prime_valid_after,prime_content_version";
pub async fn read(ex:&(impl Executor+?Sized), alliance:i64)->Result<Option<PolicyRow>,crate::Error> {
    Ok(ex.query_opt(&format!("SELECT {COLS} FROM game.sov_alliance_policy WHERE alliance_id=$1"),&[&alliance]).await?.map(|r|PolicyRow::from_row(&r)))
}
/// Lock policy before any system row, in the caller's transaction.
pub async fn lock(ex:&(impl Executor+?Sized), alliance:i64)->Result<PolicyRow,crate::Error> {
    ex.execute("INSERT INTO game.sov_alliance_policy (alliance_id) VALUES ($1) ON CONFLICT DO NOTHING",&[&alliance]).await?;
    Ok(PolicyRow::from_row(&ex.query_one(&format!("SELECT {COLS} FROM game.sov_alliance_policy WHERE alliance_id=$1 FOR UPDATE"),&[&alliance]).await?))
}
pub async fn replace(ex:&(impl Executor+?Sized), expected_revision:i64, r:&PolicyRow)->Result<bool,crate::Error> {
    Ok(ex.execute("UPDATE game.sov_alliance_policy SET current_capital_system=$3,last_capital_changed_at=$4,capital_lost_at=$5,capital_change_not_before=$6,pending_capital_system=$7,pending_capital_epoch=$8,pending_effective_at=$9,pending_content_version=$10,current_prime_hour=$11,pending_prime_hour=$12,prime_valid_after=$13,prime_content_version=$14,revision=revision+1 WHERE alliance_id=$1 AND revision=$2",&[&r.alliance_id,&expected_revision,&r.current_capital_system,&r.last_capital_changed_at,&r.capital_lost_at,&r.capital_change_not_before,&r.pending_capital_system,&r.pending_capital_epoch,&r.pending_effective_at,&r.pending_content_version,&r.current_prime_hour,&r.pending_prime_hour,&r.prime_valid_after,&r.prime_content_version]).await?==1)
}

/// Retire only a policy whose complete alliance-owned Hub set is already empty.
pub async fn retire_empty(ex: &(impl Executor + ?Sized), alliance: i64, revision: i64) -> Result<bool, crate::Error> {
    Ok(ex.execute("DELETE FROM game.sov_alliance_policy p WHERE p.alliance_id=$1 AND p.revision=$2 AND NOT EXISTS (SELECT 1 FROM game.sov_systems s WHERE s.alliance_id=p.alliance_id)", &[&alliance, &revision]).await? == 1)
}

/// Explicit persisted obligations, including alliances without a current Hub.
pub async fn obligations(ex: &(impl Executor + ?Sized)) -> Result<Vec<PolicyRow>, crate::Error> {
    Ok(ex.query(&format!("SELECT {COLS} FROM game.sov_alliance_policy WHERE pending_effective_at IS NOT NULL OR prime_valid_after IS NOT NULL ORDER BY alliance_id"), &[]).await?.iter().map(PolicyRow::from_row).collect())
}
