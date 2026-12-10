//! Corporation registry persistence in game corporations, characters,
//! employment history, applications and items.
//! Client behavior is owned by corpRegistry (eve/client/script/ui/services/corporation);
//! this module does not implement policy, notifications or transactions.

use crate::dao::characters::roles::CURRENT_CORPORATION_JOIN_SQL;
use crate::dao::characters::roles::EFFECTIVE_ROLES_SQL;
use crate::Executor;

pub struct Membership {
    pub corporation_id: i64,
    pub effective_roles: i64,
}

impl Membership {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { corporation_id: row.get("corporation_id"), effective_roles: row.get("effective_roles") }
    }
}

pub async fn membership(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Membership, crate::Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("SELECT ch.corporation_id, {} AS effective_roles {CURRENT_CORPORATION_JOIN_SQL} WHERE ch.character_id = $1", EFFECTIVE_ROLES_SQL.as_str()));
    let row = ex.query_one(SQL.as_str(), &[&char_id]).await?;
    Ok(Membership::from_row(&row))
}
/// Lock the union of explicit and corporation-derived alliances in ascending ID order,
/// before corporations, characters and applications in their respective ascending orders.
/// Return false if a corporation's alliance association changed while acquiring locks.
/// Missing explicit alliances are tolerated; callers decide whether they must exist.
pub async fn lock_admission(ex: &(impl Executor + ?Sized), alliances: &[i64], corps: &[i64], characters: &[i64]) -> Result<bool, crate::Error> {
    let before = ex.query("SELECT corporation_id, alliance_id FROM game.corporations WHERE corporation_id = ANY($1) ORDER BY corporation_id", &[&corps]).await?;
    let mut alliances: Vec<i64> = alliances.iter().copied().chain(before.iter().filter_map(|r| r.get::<_, Option<i64>>("alliance_id"))).collect();
    alliances.sort_unstable();
    alliances.dedup();
    ex.query("SELECT alliance_id FROM game.alliances WHERE alliance_id = ANY($1) ORDER BY alliance_id FOR UPDATE", &[&alliances]).await?;
    let after = ex.query("SELECT corporation_id, alliance_id FROM game.corporations WHERE corporation_id = ANY($1) ORDER BY corporation_id FOR UPDATE", &[&corps]).await?;
    if before.len() != after.len() || before.iter().zip(&after).any(|(a, b)| a.get::<_, i64>("corporation_id") != b.get::<_, i64>("corporation_id") || a.get::<_, Option<i64>>("alliance_id") != b.get::<_, Option<i64>>("alliance_id")) {
        return Ok(false);
    }
    ex.query("SELECT character_id FROM game.characters WHERE character_id = ANY($1) ORDER BY character_id FOR UPDATE", &[&characters]).await?;
    ex.query("SELECT application_id FROM game.corp_applications WHERE character_id = ANY($1) ORDER BY application_id FOR UPDATE", &[&characters]).await?;
    Ok(true)
}

/// Current organization and the beginning of this character's latest tenure.
/// Callers re-read under canonical character admission before accepting facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tenure { pub corporation_id: i64, pub tenure_start: Option<i64> }
pub async fn current_tenure(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Tenure>, crate::Error> {
    Ok(ex.query_opt(
        "SELECT ch.corporation_id, (SELECT MAX(e.start_date) FROM game.employment_history e WHERE e.char_id=ch.character_id AND e.corporation_id=ch.corporation_id) AS tenure_start FROM game.characters ch WHERE ch.character_id=$1 AND NOT ch.deleted",
        &[&character],
    ).await?.map(|row| Tenure { corporation_id: row.get("corporation_id"), tenure_start: row.get("tenure_start") }))
}

pub async fn active_character(ex: &(impl Executor + ?Sized), id: i64) -> Result<bool, crate::Error> {
    Ok(ex.query_opt("SELECT character_id FROM game.characters WHERE character_id = $1 AND NOT deleted", &[&id]).await?.is_some())
}
pub async fn character_corp(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<i64>, crate::Error> {
    Ok(ex.query_opt("SELECT corporation_id FROM game.characters WHERE character_id = $1 AND NOT deleted", &[&id]).await?.map(|r| r.get("corporation_id")))
}


struct CeoRow { ceo_id: Option<i64> }
impl CeoRow {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { ceo_id: row.get("ceo_id") }
    }
}

pub struct HeadquartersRow {
    pub station_id: Option<i64>,
    pub alliance_id: Option<i64>,
}
impl HeadquartersRow {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { station_id: row.get("station_id"), alliance_id: row.get("alliance_id") }
    }
}

pub struct SchoolRow { pub school_id: Option<i32>, pub race_id: i32 }
impl SchoolRow {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { school_id: row.get("school_id"), race_id: row.get("race_id") }
    }
}


pub struct TakenRow { pub taken: bool, pub lower_name: String }
impl TakenRow {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { taken: row.get("taken"), lower_name: row.get("lower_name") }
    }
}

struct CreatedRow { corporation_id: i64 }
impl CreatedRow {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { corporation_id: row.get("corporation_id") }
    }
}

pub async fn ceo_of(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<i64>, crate::Error> {
    Ok(ex.query_opt("SELECT ceo_id FROM game.corporations WHERE corporation_id = $1 AND NOT deleted", &[&corp]).await?.as_ref().and_then(|row| CeoRow::from_row(row).ceo_id))
}

pub async fn headquarters(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<HeadquartersRow>, crate::Error> {
    Ok(ex.query_opt("SELECT station_id, alliance_id FROM game.corporations WHERE corporation_id = $1", &[&corp]).await?
        .as_ref().map(HeadquartersRow::from_row))
}

pub async fn set_corp(ex: &(impl Executor + ?Sized), char_id: i64, corp: i64, roles: [i64; 4], now: i64) -> Result<bool, crate::Error> {
    let changed = ex.execute(
        "UPDATE game.characters SET corporation_id = $2, corp_roles = $3, corp_grantable_roles = 0, corp_title_mask = 0, corp_title = '',
             corp_roles_hq=$4, corp_roles_base=$5, corp_roles_other=$6, corp_grantable_hq=0, corp_grantable_base=0, corp_grantable_other=0,
             corp_base_id=NULL, corp_block_roles=false, corp_roles_removed_at=NULL, corp_division_id=0, corp_squadron_id=0
             WHERE character_id = $1 AND corporation_id IS DISTINCT FROM $2",
        &[&char_id, &corp, &roles[0], &roles[1], &roles[2], &roles[3]],
    ).await?;
    if changed == 0 { return Ok(false); }
    ex.execute("INSERT INTO game.employment_history (char_id, corporation_id, start_date) VALUES ($1, $2, $3)", &[&char_id, &corp, &now]).await?;
    Ok(true)
}

pub async fn school(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<SchoolRow, crate::Error> {
    let row = ex.query_one("SELECT school_id, race_id FROM game.characters WHERE character_id = $1", &[&char_id]).await?;
    Ok(SchoolRow::from_row(&row))
}


pub async fn close_corp(ex: &(impl Executor + ?Sized), corp: i64) -> Result<(), crate::Error> {
    ex.execute("UPDATE game.corporations SET deleted = true, ceo_id = NULL WHERE corporation_id = $1", &[&corp]).await?;
    Ok(())
}

pub async fn name_taken(ex: &(impl Executor + ?Sized), name: &str, ticker: &str) -> Result<TakenRow, crate::Error> {
    Ok(TakenRow::from_row(&ex.query_one(
        "SELECT EXISTS (SELECT 1 FROM game.corporations WHERE NOT deleted AND (lower(name) = lower($1) OR upper(ticker) = $2)) AS taken, lower($1) AS lower_name",
        &[&name, &ticker],
    ).await?))
}

pub struct NewCorporation<'a> {
    pub name: &'a str,
    pub ticker: &'a str,
    pub description: &'a str,
    pub url: &'a str,
    pub tax: f64,
    pub lp_tax: f64,
    pub ceo: i64,
    pub station: i64,
    pub recruiting: bool,
    pub friendly: bool,
    pub shapes: [Option<i32>; 7],
    pub now: i64,
    pub member_limit: Option<i64>,
}

pub async fn create(ex: &(impl Executor + ?Sized), corp: &NewCorporation<'_>) -> Result<i64, crate::Error> {
    Ok(CreatedRow::from_row(&ex.query_one(
        "INSERT INTO game.corporations (name, ticker, description, url, tax_rate, ceo_id, creator_id, station_id, is_recruiting, friendly_fire,
                                                    shape1, shape2, shape3, color1, color2, color3, typeface, created, member_limit, lp_tax_rate)
                     VALUES ($1, $2, $3, $4, $5, $6, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19) RETURNING corporation_id",
        &[&corp.name, &corp.ticker, &corp.description, &corp.url, &corp.tax, &corp.ceo, &corp.station, &corp.recruiting, &corp.friendly,
          &corp.shapes[0], &corp.shapes[1], &corp.shapes[2], &corp.shapes[3], &corp.shapes[4], &corp.shapes[5], &corp.shapes[6], &corp.now, &corp.member_limit, &corp.lp_tax],
    ).await?).corporation_id)
}

pub struct Application {
    pub application_id: i64,
    pub corporation_id: i64,
    pub character_id: i64,
    pub application_text: String,
    pub status: i32,
    pub created: i64,
    pub custom_message: String,
}

impl Application {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { application_id: r.get("application_id"), corporation_id: r.get("corporation_id"), character_id: r.get("character_id"), application_text: r.get("application_text"), status: r.get("status"), created: r.get("created"), custom_message: r.get("custom_message") }
    }
}

const APPLICATION_SELECT: &str = "SELECT application_id, corporation_id, character_id, application_text, status, created, custom_message FROM game.corp_applications";

pub enum ApplicationFilter { Character, Corporation }

pub async fn applications(ex: &(impl Executor + ?Sized), filter: ApplicationFilter, arg: i64, open: &[i32]) -> Result<Vec<Application>, crate::Error> {
    let where_sql = match filter { ApplicationFilter::Character => "character_id = $1", ApplicationFilter::Corporation => "corporation_id = $1" };
    Ok(ex.query(&format!("{APPLICATION_SELECT} WHERE {where_sql} AND status = ANY($2) ORDER BY application_id"), &[&arg, &open]).await?.iter().map(Application::from_row).collect())
}

pub async fn old_applications(ex: &(impl Executor + ?Sized), character: i64, open: &[i32], limit: i64) -> Result<Vec<Application>, crate::Error> {
    Ok(ex.query(&format!("{APPLICATION_SELECT} WHERE character_id = $1 AND NOT (status = ANY($2)) ORDER BY application_id DESC LIMIT $3"), &[&character, &open, &limit]).await?.iter().map(Application::from_row).collect())
}
pub async fn old_corporation_applications(ex: &(impl Executor + ?Sized), corp: i64, open: &[i32]) -> Result<Vec<Application>, crate::Error> {
    Ok(ex.query(&format!("{APPLICATION_SELECT} WHERE corporation_id = $1 AND NOT (status = ANY($2)) ORDER BY application_id DESC"), &[&corp, &open]).await?.iter().map(Application::from_row).collect())
}

pub async fn application_managers(ex: &(impl Executor + ?Sized), corp: i64, roles: i64) -> Result<Vec<i64>, crate::Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("SELECT ch.character_id {CURRENT_CORPORATION_JOIN_SQL} WHERE ch.corporation_id = $1 AND NOT ch.deleted AND ({} & $2) <> 0 ORDER BY ch.character_id", EFFECTIVE_ROLES_SQL.as_str()));
    Ok(ex.query(SQL.as_str(), &[&corp, &roles]).await?.iter().map(|r| r.get("character_id")).collect())
}


pub async fn application(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<Application>, crate::Error> {
    Ok(ex.query_opt(&format!("{APPLICATION_SELECT} WHERE application_id = $1"), &[&id]).await?.as_ref().map(Application::from_row))
}

pub async fn update_application(ex: &(impl Executor + ?Sized), id: i64, status: i32, message: &str, current: i32) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.corp_applications SET status = $2, custom_message = $3 WHERE application_id = $1 AND status = $4", &[&id, &status, &message, &current]).await
}

pub async fn withdraw_applications(ex: &(impl Executor + ?Sized), applicant: i64, id: i64, status: i32, open: &[i32]) -> Result<Vec<Application>, crate::Error> {
    Ok(ex.query("UPDATE game.corp_applications SET status = $3 WHERE character_id = $1 AND application_id <> $2 AND status = ANY($4) RETURNING application_id, corporation_id, character_id, application_text, status, created, custom_message", &[&applicant, &id, &status, &open]).await?.iter().map(Application::from_row).collect())
}

#[derive(Clone, Copy)]
pub enum MemberFilter { All, Include, Exclude }

pub struct Member {
    pub character_id: i64,
    pub roles: i64,
    pub start_date: i64,
    pub station_id: Option<i64>,
    pub solar_system_id: Option<i64>,
    pub logon_date: Option<i64>, pub logoff_date: Option<i64>,
    pub ship_type_id: Option<i32>,
    pub grantable_roles: i64,
    pub roles_hq: i64, pub roles_base: i64, pub roles_other: i64,
    pub grantable_hq: i64, pub grantable_base: i64, pub grantable_other: i64,
    pub base: Option<i64>, pub blocked: bool,
    pub division: i64, pub squadron: i64,
    pub title_mask: i64,
    pub title: String,
}

impl Member {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { character_id: r.get("character_id"), roles: r.get("corp_roles"), start_date: r.get("start_date"), station_id: r.get("station_id"), solar_system_id: r.get("solar_system_id"), logon_date: r.get("logon_date"), logoff_date: r.get("logoff_date"), ship_type_id: r.get("ship_type_id"), grantable_roles: r.get("corp_grantable_roles"), title_mask: r.get("corp_title_mask"), title: r.get("corp_title"),
            roles_hq: r.get("corp_roles_hq"), roles_base: r.get("corp_roles_base"), roles_other: r.get("corp_roles_other"),
            grantable_hq: r.get("corp_grantable_hq"), grantable_base: r.get("corp_grantable_base"), grantable_other: r.get("corp_grantable_other"),
            base: r.get("corp_base_id"), blocked: r.get("corp_block_roles"), division: r.get("corp_division_id"), squadron: r.get("corp_squadron_id") }
    }
}

const MEMBER_SELECT: &str = "SELECT ch.character_id, ch.corp_roles,
        COALESCE((SELECT max(e.start_date) FROM game.employment_history e WHERE e.char_id = ch.character_id AND e.corporation_id = ch.corporation_id),
                 (extract(epoch FROM ch.created_at) * $3::bigint)::bigint + $4::bigint) AS start_date,
        ch.station_id, ch.solar_system_id, (extract(epoch FROM ch.observed_logon_at) * $3::bigint)::bigint + $4::bigint AS logon_date,
        (extract(epoch FROM ch.observed_logoff_at) * $3::bigint)::bigint + $4::bigint AS logoff_date,
        (SELECT type_id FROM game.items WHERE item_id = ch.ship_id) AS ship_type_id, ch.corp_grantable_roles, ch.corp_title_mask, ch.corp_title,
        ch.corp_roles_hq,ch.corp_roles_base,ch.corp_roles_other,ch.corp_grantable_hq,ch.corp_grantable_base,ch.corp_grantable_other,ch.corp_base_id,ch.corp_block_roles,ch.corp_division_id,ch.corp_squadron_id
    FROM game.characters ch";

pub async fn members(ex: &(impl Executor + ?Sized), corp: i64, filter: MemberFilter, ids: &[i64], second: i64, epoch: i64) -> Result<Vec<Member>, crate::Error> {
    let extra = match filter { MemberFilter::All => "AND $2::bigint[] IS NOT NULL", MemberFilter::Include => "AND ch.character_id = ANY($2)", MemberFilter::Exclude => "AND ch.character_id <> ALL($2)" };
    let sql = format!("{MEMBER_SELECT} WHERE ch.corporation_id = $1 AND NOT ch.deleted {extra} ORDER BY ch.character_id");
    Ok(ex.query(&sql, &[&corp, &ids, &second, &epoch]).await?.iter().map(Member::from_row).collect())
}
struct MemberCount { count: i64 }
impl MemberCount {
    fn from_row(row: &tokio_postgres::Row) -> Self { Self { count: row.get("count") } }
}
/// Stable one-based corporation member page and total membership.
pub async fn member_page(ex: &(impl Executor + ?Sized), corp: i64, page: i64, per_page: i64, second: i64, epoch: i64) -> Result<(Vec<Member>, i64), crate::Error> {
    let count = MemberCount::from_row(&ex.query_one("SELECT count(*) AS count FROM game.characters WHERE corporation_id=$1 AND NOT deleted", &[&corp]).await?).count;
    let ids: &[i64] = &[];
    let offset = (page - 1) * per_page;
    let sql = format!("{MEMBER_SELECT} WHERE ch.corporation_id=$1 AND NOT ch.deleted AND $2::bigint[] IS NOT NULL ORDER BY ch.character_id LIMIT $5 OFFSET $6");
    let rows = ex.query(&sql, &[&corp, &ids, &second, &epoch, &per_page, &offset]).await?;
    Ok((rows.iter().map(Member::from_row).collect(), count))
}
/// Persisted station and role-removal timestamp used by leave/kick admission.
pub async fn exit_facts(ex: &(impl Executor + ?Sized), character: i64) -> Result<(Option<i64>, Option<i64>), crate::Error> {
    let row = ex.query_one("SELECT station_id, corp_roles_removed_at FROM game.characters WHERE character_id=$1", &[&character]).await?;
    Ok((row.get("station_id"), row.get("corp_roles_removed_at")))
}


pub struct Employment {
    pub corporation_id: i64,
    pub start_date: i64,
}

impl Employment {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { corporation_id: row.get("corporation_id"), start_date: row.get("start_date") }
    }
}

pub async fn employment(ex: &(impl Executor + ?Sized), char_id: i64, second: i64, epoch: i64) -> Result<Vec<Employment>, crate::Error> {
    Ok(ex.query(
        "SELECT corporation_id, start_date FROM game.employment_history WHERE char_id = $1
             UNION ALL
             SELECT ch.corporation_id, (extract(epoch FROM ch.created_at) * $2::bigint)::bigint + $3::bigint
             FROM game.characters ch WHERE ch.character_id = $1 AND NOT EXISTS (SELECT 1 FROM game.employment_history WHERE char_id = $1)
             ORDER BY 2 DESC",
        &[&char_id, &second, &epoch],
    ).await?.iter().map(Employment::from_row).collect())
}

pub struct Corporation {
    pub name: String,
    pub description: String,
    pub ticker: String,
    pub url: String,
    pub tax_rate: f64,
    pub lp_tax_rate: f64,
    pub creator_id: i64,
    pub ceo_id: Option<i64>,
    pub station_id: i64,
    pub is_recruiting: bool,
    pub friendly_fire: bool,
    pub logo: [Option<i64>; 7],
    pub created: i64,
    pub deleted: bool,
    pub member_count: i64,
    pub member_limit: Option<i64>,
    pub alliance_id: Option<i64>,
    pub chosen_executor_id: Option<i64>,
    pub division_names: Option<Vec<Option<String>>>,
}

impl Corporation {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self {
            name: r.get("name"), description: r.get("description"), ticker: r.get("ticker"), url: r.get("url"),
            tax_rate: r.get("tax_rate"), lp_tax_rate: r.get("lp_tax_rate"), creator_id: r.get("creator_id"),
            ceo_id: r.get("ceo_id"), station_id: r.get("station_id"), is_recruiting: r.get("is_recruiting"),
            friendly_fire: r.get("friendly_fire"), logo: [r.get("shape1"), r.get("shape2"), r.get("shape3"), r.get("color1"), r.get("color2"), r.get("color3"), r.get("typeface")],
            created: r.get("created"), deleted: r.get("deleted"), member_count: r.get("member_count"), member_limit: r.get("member_limit"),
            alliance_id: r.get("alliance_id"), chosen_executor_id: r.get("chosen_executor_id"), division_names: r.get("division_names"),
        }
    }
}

pub async fn corporation(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<Corporation>, crate::Error> {
    Ok(ex.query_opt(
        "SELECT name, description, ticker, url, tax_rate, lp_tax_rate, creator_id, ceo_id, station_id, is_recruiting, friendly_fire,
                    shape1::bigint AS shape1, shape2::bigint AS shape2, shape3::bigint AS shape3, color1::bigint AS color1, color2::bigint AS color2, color3::bigint AS color3, typeface::bigint AS typeface, created, deleted,
                    (SELECT count(*) FROM game.characters ch WHERE ch.corporation_id = $1 AND NOT ch.deleted) AS member_count, member_limit, alliance_id, chosen_executor_id, division_names
             FROM game.corporations WHERE corporation_id = $1",
        &[&corp],
    ).await?.as_ref().map(Corporation::from_row))
}

/// Callers lock the corporation row before reading or changing its ability snapshot.
pub async fn capacity(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<(Option<i64>, Option<i64>, i64)>, crate::Error> {
    Ok(ex.query_opt("SELECT ceo_id, member_limit, (SELECT count(*) FROM game.characters WHERE corporation_id = $1 AND NOT deleted) AS member_count FROM game.corporations WHERE corporation_id = $1 AND NOT deleted", &[&corp])
        .await?.map(|r| (r.get("ceo_id"), r.get("member_limit"), r.get("member_count"))))
}

pub async fn set_member_limit(ex: &(impl Executor + ?Sized), corp: i64, ceo: i64, limit: i64) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.corporations SET member_limit = $3 WHERE corporation_id = $1 AND ceo_id = $2 AND NOT deleted", &[&corp, &ceo, &limit]).await
}
