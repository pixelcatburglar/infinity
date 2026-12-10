//! Persistent corporation decorations, ordered graphics, repeat awards and recipient privacy.
//! Mirrors corporationSvc medal queries. Uses game.corp_medals, corp_medal_graphics,
//! corp_medal_awards and corp_medal_visibility; transactions and wire encoding belong to social.
use crate::{Error, Executor};

pub struct Medal {
    pub id: i64, pub corporation: i64, pub creator: i64, pub title: String,
    pub description: String, pub date: i64, pub recipients: i64,
}
impl Medal {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { id: r.get("medal_id"), corporation: r.get("corporation_id"), creator: r.get("creator_id"), title: r.get("title"), description: r.get("description"), date: r.get("created_at"), recipients: r.get("recipients") }
    }
}
#[derive(Clone)]
pub struct Graphic { pub medal: i64, pub part: i64, pub graphic: String, pub color: i64 }
impl Graphic {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { medal: r.get("medal_id"), part: r.get("part"), graphic: r.get("graphic"), color: r.get("color") }
    }
}
pub struct Award {
    pub medal: i64, pub recipient: i64, pub issuer: i64, pub reason: String,
    pub date: i64, pub status: i64, pub title: String, pub description: String,
}
impl Award {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { medal: r.get("medal_id"), recipient: r.get("recipient_id"), issuer: r.get("issuer_id"), reason: r.get("reason"), date: r.get("issued_at"), status: r.get("status"), title: r.get("title"), description: r.get("description") }
    }
}
pub async fn create(ex: &(impl Executor + ?Sized), corp: i64, creator: i64, title: &str, description: &str, now: i64) -> Result<i64, Error> {
    Ok(ex.query_one("INSERT INTO game.corp_medals(corporation_id,creator_id,title,description,created_at) VALUES($1,$2,$3,$4,$5) RETURNING medal_id", &[&corp,&creator,&title,&description,&now]).await?.get("medal_id"))
}
pub async fn insert_graphic(ex: &(impl Executor + ?Sized), medal: i64, ordinal: i64, g: &Graphic) -> Result<(), Error> {
    ex.execute("INSERT INTO game.corp_medal_graphics(medal_id,ordinal,part,graphic,color) VALUES($1,$2,$3,$4,$5)", &[&medal,&ordinal,&g.part,&g.graphic,&g.color]).await?;
    Ok(())
}
pub async fn for_corporation(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Vec<Medal>, Error> {
    Ok(ex.query("SELECT m.*, (SELECT count(*) FROM game.corp_medal_awards a WHERE a.medal_id=m.medal_id) AS recipients FROM game.corp_medals m WHERE corporation_id=$1 ORDER BY created_at,medal_id", &[&corp]).await?.iter().map(Medal::from_row).collect())
}
pub async fn details(ex: &(impl Executor + ?Sized), medal: i64) -> Result<Option<Medal>, Error> {
    Ok(ex.query_opt("SELECT m.*, (SELECT count(*) FROM game.corp_medal_awards a WHERE a.medal_id=m.medal_id) AS recipients FROM game.corp_medals m WHERE medal_id=$1", &[&medal]).await?.as_ref().map(Medal::from_row))
}
pub async fn graphics(ex: &(impl Executor + ?Sized), medals: &[i64]) -> Result<Vec<Graphic>, Error> {
    Ok(ex.query("SELECT medal_id,part,graphic,color FROM game.corp_medal_graphics WHERE medal_id=ANY($1) ORDER BY medal_id,ordinal", &[&medals]).await?.iter().map(Graphic::from_row).collect())
}
/// Only the recipient can see private awards; deleted awards are never projected.
pub async fn awards(ex: &(impl Executor + ?Sized), medal: Option<i64>, recipient: Option<i64>, viewer: i64) -> Result<Vec<Award>, Error> {
    Ok(ex.query("SELECT a.medal_id,a.recipient_id,a.issuer_id,a.reason,a.issued_at,v.status,m.title,m.description FROM game.corp_medal_awards a JOIN game.corp_medals m USING(medal_id) JOIN game.corp_medal_visibility v USING(medal_id,recipient_id) WHERE ($1::bigint IS NULL OR a.medal_id=$1) AND ($2::bigint IS NULL OR a.recipient_id=$2) AND (v.status=3 OR (a.recipient_id=$3 AND v.status=2)) ORDER BY a.issued_at,a.award_id", &[&medal,&recipient,&viewer]).await?.iter().map(Award::from_row).collect())
}
pub async fn issue(ex: &(impl Executor + ?Sized), medal: i64, recipient: i64, issuer: i64, reason: &str, now: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.corp_medal_awards(medal_id,recipient_id,issuer_id,reason,issued_at) VALUES($1,$2,$3,$4,$5)", &[&medal,&recipient,&issuer,&reason,&now]).await?;
    ex.execute("INSERT INTO game.corp_medal_visibility(medal_id,recipient_id,status) VALUES($1,$2,2) ON CONFLICT(medal_id,recipient_id) DO UPDATE SET status=CASE WHEN game.corp_medal_visibility.status=1 THEN 2 ELSE game.corp_medal_visibility.status END", &[&medal,&recipient]).await?;
    Ok(())
}
pub async fn set_visibility(ex: &(impl Executor + ?Sized), medal: i64, recipient: i64, status: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.corp_medal_visibility SET status=$3 WHERE medal_id=$1 AND recipient_id=$2", &[&medal,&recipient,&status]).await? == 1)
}
