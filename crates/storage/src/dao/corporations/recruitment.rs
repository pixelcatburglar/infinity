//! Persistent recruitment adverts and current-member recruiters for corpRecProxy.
//! Mirrors corporation/base_corporation.py and recruitment/recruitmentEntry.py.
//! Uses game corporation, character and recruitment tables; no static catalogue is stored.
use crate::{Executor, Error};

pub struct Ad {
    pub id: i64, pub corporation: i64, pub alliance: Option<i64>, pub title: String,
    pub description: String, pub types: i64, pub languages: Option<i64>, pub other: i64,
    pub hours: i64, pub sp: i64, pub members: i64, pub created: i64, pub expires: i64,
}
impl Ad {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { id:r.get("ad_id"), corporation:r.get("corporation_id"), alliance:r.get("alliance_id"),
            title:r.get("title"), description:r.get("description"), types:r.get("type_mask"),
            languages:r.get("lang_mask"), other:r.get("other_mask"), hours:r.get("hour_mask"),
            sp:r.get("min_sp"), members:r.get("member_count"), created:r.get("created_at"), expires:r.get("expires_at") }
    }
}
const SELECT: &str = "SELECT a.*,c.alliance_id,(SELECT count(*) FROM game.characters ch WHERE ch.corporation_id=c.corporation_id AND NOT ch.deleted) AS member_count FROM game.corp_recruitment_ads a JOIN game.corporations c USING(corporation_id)";

pub async fn ads(ex: &(impl Executor + ?Sized), corp: i64, now: Option<i64>) -> Result<Vec<Ad>,Error> {
    Ok(ex.query(&format!("{SELECT} WHERE a.corporation_id=$1 AND NOT c.deleted AND ($2::bigint IS NULL OR a.expires_at>$2) ORDER BY a.ad_id"), &[&corp,&now]).await?.iter().map(Ad::from_row).collect())
}
pub async fn ad(ex: &(impl Executor + ?Sized), corp:i64, id:i64, now:Option<i64>) -> Result<Option<Ad>,Error> {
    Ok(ex.query_opt(&format!("{SELECT} WHERE a.corporation_id=$1 AND a.ad_id=$2 AND NOT c.deleted AND ($3::bigint IS NULL OR a.expires_at>$3)"), &[&corp,&id,&now]).await?.as_ref().map(Ad::from_row))
}
pub async fn recruiters(ex: &(impl Executor + ?Sized), id:i64, now:i64, own:i64) -> Result<Vec<i64>,Error> {
    Ok(ex.query("SELECT r.character_id FROM game.corp_recruitment_recruiters r JOIN game.corp_recruitment_ads a USING(ad_id) JOIN game.corporations c USING(corporation_id) JOIN game.characters ch ON ch.character_id=r.character_id AND ch.corporation_id=a.corporation_id AND NOT ch.deleted WHERE r.ad_id=$1 AND NOT c.deleted AND (a.expires_at>$2 OR a.corporation_id=$3) ORDER BY r.ordinal", &[&id,&now,&own]).await?.iter().map(|r|r.get("character_id")).collect())
}
pub struct Input<'a> {
    pub title:&'a str, pub description:&'a str, pub types:i64, pub languages:Option<i64>,
    pub other:i64, pub hours:i64, pub sp:i64,
}
pub async fn create(ex:&(impl Executor + ?Sized), corp:i64, actor:i64, input:&Input<'_>, now:i64, expires:i64, limit:i64) -> Result<Option<i64>,Error> {
    Ok(ex.query_opt("INSERT INTO game.corp_recruitment_ads(corporation_id,creator_id,title,description,type_mask,lang_mask,other_mask,hour_mask,min_sp,created_at,expires_at) SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11 WHERE (SELECT count(*) FROM game.corp_recruitment_ads WHERE corporation_id=$1)<$12 RETURNING ad_id", &[&corp,&actor,&input.title,&input.description,&input.types,&input.languages,&input.other,&input.hours,&input.sp,&now,&expires,&limit]).await?.map(|r|r.get("ad_id")))
}
pub async fn update(ex:&(impl Executor + ?Sized), corp:i64,id:i64,input:&Input<'_>,expires:i64) -> Result<bool,Error> {
    Ok(ex.execute("UPDATE game.corp_recruitment_ads SET title=$3,description=$4,type_mask=$5,lang_mask=$6,other_mask=$7,hour_mask=$8,min_sp=$9,expires_at=$10 WHERE corporation_id=$1 AND ad_id=$2", &[&corp,&id,&input.title,&input.description,&input.types,&input.languages,&input.other,&input.hours,&input.sp,&expires]).await?==1)
}
pub async fn delete(ex:&(impl Executor + ?Sized),corp:i64,id:i64) -> Result<bool,Error> {
    Ok(ex.execute("DELETE FROM game.corp_recruitment_ads WHERE corporation_id=$1 AND ad_id=$2", &[&corp,&id]).await?==1)
}
/// Validate the complete set before replacing it; callers hold corporation admission locks.
pub async fn replace_recruiters(ex:&(impl Executor + ?Sized),corp:i64,id:i64,ids:&[i64]) -> Result<bool,Error> {
    let count:i64=ex.query_one("SELECT count(*) AS count FROM game.characters WHERE corporation_id=$1 AND character_id=ANY($2) AND NOT deleted", &[&corp,&ids]).await?.get("count");
    if count!=ids.len() as i64 { return Ok(false); }
    ex.execute("DELETE FROM game.corp_recruitment_recruiters WHERE ad_id=$1", &[&id]).await?;
    ex.execute("INSERT INTO game.corp_recruitment_recruiters(ad_id,character_id,ordinal) SELECT $1,character_id,ordinal FROM unnest($2::bigint[]) WITH ORDINALITY AS t(character_id,ordinal) ORDER BY character_id", &[&id,&ids]).await?;
    Ok(true)
}
pub async fn remove_departed_recruiter(ex:&(impl Executor + ?Sized),corp:i64,character:i64) -> Result<bool,Error> {
    Ok(ex.execute("DELETE FROM game.corp_recruitment_recruiters r USING game.corp_recruitment_ads a WHERE r.ad_id=a.ad_id AND a.corporation_id=$1 AND r.character_id=$2", &[&corp,&character]).await?>0)
}
pub struct Search {
    pub types:i64,pub languages:Option<i64>,pub exclude_alliances:bool,pub exclude_friendly:bool,
    pub sp:i64,pub min_members:i64,pub max_members:i64,pub isk_tax:f64,pub lp_tax:f64,pub hours:i64,pub other:i64,
}
pub async fn search(ex:&(impl Executor + ?Sized),f:&Search,now:i64)->Result<Vec<Ad>,Error>{
    let friendly=super::aggression::effective_sql("c","$1");
    let sql=format!("{SELECT} WHERE NOT c.deleted AND a.expires_at>$1 AND ($2::bigint=0 OR a.type_mask & $2<>0) AND ($3::bigint IS NULL OR $3=0 OR COALESCE(a.lang_mask,0) & $3<>0) AND (NOT $4 OR c.alliance_id IS NULL) AND (NOT $5 OR NOT ({friendly})) AND a.min_sp<=$6 AND (SELECT count(*) FROM game.characters ch WHERE ch.corporation_id=c.corporation_id AND NOT ch.deleted) BETWEEN $7 AND $8 AND c.tax_rate<=$9 AND c.lp_tax_rate<=$10 AND ($11::bigint=0 OR a.hour_mask & $11<>0) AND ($12::bigint=0 OR a.other_mask & $12<>0) ORDER BY a.ad_id");
    Ok(ex.query(&sql,&[&now,&f.types,&f.languages,&f.exclude_alliances,&f.exclude_friendly,&f.sp,&f.min_members,&f.max_members,&f.isk_tax,&f.lp_tax,&f.hours,&f.other]).await?.iter().map(Ad::from_row).collect())
}
