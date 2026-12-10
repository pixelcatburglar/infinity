//! Corporation project contribution units and cumulative earned cash rights.
//! Uses game.corporation_project_participants and entitlements; callers own project locks.
use crate::Executor;
use super::{ParticipantRow, EntitlementRow, count, money};
use infinity_core::{isk::IskAmount,binary_amount::rational::{RationalAmount,validate_remainder}};
impl ParticipantRow {
    fn from_row(r:&tokio_postgres::Row)->Result<Self,crate::Error>{
        let remainder=RationalAmount{coefficient:r.try_get("remainder_coefficient")?,exponent:r.try_get("remainder_exponent")?};
        validate_remainder(&remainder).map_err(super::invalid)?;
        Ok(Self{project_id:r.try_get("project_id")?,character_id:r.try_get("character_id")?,progress:count(r,"progress")?,revision:r.try_get("revision")?,remainder})
    }
}
impl EntitlementRow {
    fn from_row(r:&tokio_postgres::Row)->Result<Self,crate::Error>{ Ok(Self{project_id:r.try_get("project_id")?,pool_index:r.try_get("pool_index")?,character_id:r.try_get("character_id")?,earned:money(r,"earned")?,paid:money(r,"paid")?,redeemed_units:count(r,"redeemed_units")?}) }
}
const PARTICIPANT_COLUMNS:&str="project_id::text AS project_id,character_id,progress::text AS progress,revision,remainder_coefficient,remainder_exponent";
const ENTITLEMENT_COLUMNS:&str="project_id::text AS project_id,pool_index,character_id,earned::text AS earned,paid::text AS paid,redeemed_units::text AS redeemed_units";
pub async fn get(ex:&(impl Executor+?Sized),id:&str,character:i64)->Result<Option<ParticipantRow>,crate::Error>{
    ex.query_opt(&format!("SELECT {PARTICIPANT_COLUMNS} FROM game.corporation_project_participants WHERE project_id=$1::text::uuid AND character_id=$2"),&[&id,&character]).await?.as_ref().map(ParticipantRow::from_row).transpose()
}
pub async fn list(ex:&(impl Executor+?Sized),id:&str,after:Option<i64>,limit:i64)->Result<Vec<ParticipantRow>,crate::Error>{
    ex.query(&format!("SELECT {PARTICIPANT_COLUMNS} FROM game.corporation_project_participants WHERE project_id=$1::text::uuid AND progress>0 AND ($2::bigint IS NULL OR character_id>$2) ORDER BY character_id LIMIT $3"),&[&id,&after,&limit]).await?.iter().map(ParticipantRow::from_row).collect()
}
pub async fn earned_actor_ids(ex:&(impl Executor+?Sized),id:&str)->Result<Vec<i64>,crate::Error>{
    Ok(ex.query("SELECT character_id FROM game.corporation_project_participants WHERE project_id=$1::text::uuid AND progress>0 ORDER BY character_id",&[&id]).await?.iter().map(|r|r.get("character_id")).collect())
}
/// Guard the actor's own progress and carry together, including fraction-only contributions.
pub async fn apply_progress(ex:&(impl Executor+?Sized),id:&str,character:i64,expected_revision:Option<i64>,progress:u64,remainder:&RationalAmount)->Result<Option<ParticipantRow>,crate::Error>{
    validate_remainder(remainder).map_err(super::invalid)?;
    let row=if let Some(revision)=expected_revision{
        ex.query_opt(&format!("UPDATE game.corporation_project_participants SET progress=$4::text::numeric,remainder_coefficient=$5,remainder_exponent=$6,revision=revision+1 WHERE project_id=$1::text::uuid AND character_id=$2 AND revision=$3 AND progress<=$4::text::numeric RETURNING {PARTICIPANT_COLUMNS}"),&[&id,&character,&revision,&progress.to_string(),&remainder.coefficient,&remainder.exponent]).await?
    }else{
        ex.query_opt(&format!("INSERT INTO game.corporation_project_participants(project_id,character_id,progress,remainder_coefficient,remainder_exponent) VALUES($1::text::uuid,$2,$3::text::numeric,$4,$5) ON CONFLICT(project_id,character_id) DO NOTHING RETURNING {PARTICIPANT_COLUMNS}"),&[&id,&character,&progress.to_string(),&remainder.coefficient,&remainder.exponent]).await?
    };
    row.as_ref().map(ParticipantRow::from_row).transpose()
}
pub async fn entitlements(ex:&(impl Executor+?Sized),id:&str,character:i64)->Result<Vec<EntitlementRow>,crate::Error>{
    ex.query(&format!("SELECT {ENTITLEMENT_COLUMNS} FROM game.corporation_project_entitlements WHERE project_id=$1::text::uuid AND character_id=$2 ORDER BY pool_index"),&[&id,&character]).await?.iter().map(EntitlementRow::from_row).collect()
}
pub async fn upsert_entitlement(ex:&(impl Executor+?Sized),id:&str,index:i32,character:i64,earned:IskAmount)->Result<bool,crate::Error>{
    Ok(ex.execute("INSERT INTO game.corporation_project_entitlements(project_id,pool_index,character_id,earned) VALUES($1::text::uuid,$2,$3,$4::text::numeric) ON CONFLICT(project_id,pool_index,character_id) DO UPDATE SET earned=EXCLUDED.earned WHERE game.corporation_project_entitlements.earned<=EXCLUDED.earned",&[&id,&index,&character,&earned.decimal()]).await?==1)
}
pub async fn record_payment(ex:&(impl Executor+?Sized),old:&EntitlementRow,amount:IskAmount,units:u64)->Result<bool,crate::Error>{
    Ok(ex.execute("UPDATE game.corporation_project_entitlements SET paid=paid+$5::text::numeric,redeemed_units=$6::text::numeric WHERE project_id=$1::text::uuid AND pool_index=$2 AND character_id=$3 AND paid=$4::text::numeric AND $5::text::numeric>=0 AND earned-paid=$5::text::numeric AND redeemed_units<=$6::text::numeric",&[&old.project_id,&old.pool_index,&old.character_id,&old.paid.decimal(),&amount.decimal(),&units.to_string()]).await?==1)
}
pub async fn unpaid_project_ids(ex:&(impl Executor+?Sized),character:i64)->Result<Vec<String>,crate::Error>{
    Ok(ex.query("SELECT DISTINCT e.project_id::text AS project_id FROM game.corporation_project_entitlements e JOIN game.corporation_project_participants a USING(project_id,character_id) WHERE e.character_id=$1 AND (e.earned>e.paid OR e.redeemed_units<a.progress) ORDER BY project_id",&[&character]).await?.iter().map(|r|r.get("project_id")).collect())
}
