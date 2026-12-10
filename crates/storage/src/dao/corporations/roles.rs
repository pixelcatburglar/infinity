//! Corporation roles, titles and CEO persistence for corpRegistry.
//! Mirrors eve/client/script/ui/services/corporation; uses game characters,
//! corporations and corp_titles. Policy and notifications are unsupported.

use crate::Executor;
/// Serialize the one-time legacy folded-role cutover using the validated static local mask.
pub async fn migrate_scopes(ex: &(impl Executor + ?Sized), local: i64) -> Result<(), crate::Error> {
    let claimed = ex.execute("INSERT INTO game.corp_role_scope_migration(id) VALUES (true) ON CONFLICT DO NOTHING", &[]).await?;
    if claimed == 0 { return Ok(()); }
    ex.execute("UPDATE game.characters SET corp_roles_hq=corp_roles & $1, corp_roles_base=corp_roles & $1, corp_roles_other=corp_roles & $1, corp_grantable_hq=corp_grantable_roles & $1, corp_grantable_base=corp_grantable_roles & $1, corp_grantable_other=corp_grantable_roles & $1, corp_roles=corp_roles & ~$1, corp_grantable_roles=corp_grantable_roles & ~$1", &[&local]).await?;
    ex.execute("UPDATE game.corp_titles SET roles_hq=roles_hq | (roles & $1), roles_base=roles_base | (roles & $1), roles_other=roles_other | (roles & $1), grantable_hq=grantable_hq | (grantable_roles & $1), grantable_base=grantable_base | (grantable_roles & $1), grantable_other=grantable_other | (grantable_roles & $1), roles=roles & ~$1, grantable_roles=grantable_roles & ~$1", &[&local]).await?;
    Ok(())
}

#[derive(Clone)]
pub struct Title {
    pub title_id: i64,
    pub name: String,
    pub roles: i64,
    pub grantable_roles: i64,
    pub roles_hq: i64,
    pub grantable_hq: i64,
    pub roles_base: i64,
    pub grantable_base: i64,
    pub roles_other: i64,
    pub grantable_other: i64,
}
impl Title {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self {
            title_id: r.get("title_id"),
            name: r.get("name"),
            roles: r.get("roles"),
            grantable_roles: r.get("grantable_roles"),
            roles_hq: r.get("roles_hq"),
            grantable_hq: r.get("grantable_hq"),
            roles_base: r.get("roles_base"),
            grantable_base: r.get("grantable_base"),
            roles_other: r.get("roles_other"),
            grantable_other: r.get("grantable_other"),
        }
    }
}
struct CharacterId {
    character_id: i64,
}
impl CharacterId {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { character_id: r.get("character_id") }
    }
}

pub struct Info {
    pub corporation_id: i64,
    pub alliance_id: Option<i64>,
    pub corp_title: String,
    pub corp_title_mask: i64,
}
impl Info {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self {
            corporation_id: r.get("corporation_id"),
            alliance_id: r.get("alliance_id"),
            corp_title: r.get("corp_title"),
            corp_title_mask: r.get("corp_title_mask"),
        }
    }
}
pub struct TitleName {
    pub title_id: i64,
    pub name: String,
}
impl TitleName {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self {
            title_id: r.get("title_id"),
            name: r.get("name"),
        }
    }
}

#[derive(Clone)]
pub struct MemberRoles {
    pub character: i64,
    pub roles: [i64; 4], pub grantable: [i64; 4],
    pub base: Option<i64>, pub blocked: bool,
    pub division: i64, pub squadron: i64,
    pub title_mask: i64, pub title: String,
}
impl MemberRoles {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        Self { character: r.get("character_id"), roles: [r.get("corp_roles"), r.get("corp_roles_hq"), r.get("corp_roles_base"), r.get("corp_roles_other")],
            grantable: [r.get("corp_grantable_roles"), r.get("corp_grantable_hq"), r.get("corp_grantable_base"), r.get("corp_grantable_other")],
            base: r.get("corp_base_id"), blocked: r.get("corp_block_roles"), division: r.get("corp_division_id"), squadron: r.get("corp_squadron_id"), title_mask: r.get("corp_title_mask"), title: r.get("corp_title") }
    }
}
pub async fn members(ex: &(impl Executor + ?Sized), targets: &[i64]) -> Result<Vec<MemberRoles>, crate::Error> {
    Ok(ex.query("SELECT character_id,corp_roles,corp_roles_hq,corp_roles_base,corp_roles_other,corp_grantable_roles,corp_grantable_hq,corp_grantable_base,corp_grantable_other,corp_base_id,corp_block_roles,corp_division_id,corp_squadron_id,corp_title_mask,corp_title FROM game.characters WHERE character_id=ANY($1) AND NOT deleted ORDER BY character_id", &[&targets]).await?.iter().map(MemberRoles::from_row).collect())
}
pub async fn write_member(ex: &(impl Executor + ?Sized), target: i64, corporation: i64, m: &MemberRoles) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.characters SET corp_roles=$3,corp_roles_hq=$4,corp_roles_base=$5,corp_roles_other=$6,corp_grantable_roles=$7,corp_grantable_hq=$8,corp_grantable_base=$9,corp_grantable_other=$10,corp_base_id=$11,corp_block_roles=$12,corp_title_mask=$13,corp_title=$14,corp_division_id=$15,corp_squadron_id=$16 WHERE character_id=$1 AND corporation_id=$2",
        &[&target,&corporation,&m.roles[0],&m.roles[1],&m.roles[2],&m.roles[3],&m.grantable[0],&m.grantable[1],&m.grantable[2],&m.grantable[3],&m.base,&m.blocked,&m.title_mask,&m.title,&m.division,&m.squadron]).await? != 0)
}
pub async fn removal_clock(ex: &(impl Executor + ?Sized), target: i64, value: Option<i64>) -> Result<(), crate::Error> {
    ex.execute("UPDATE game.characters SET corp_roles_removed_at=$2 WHERE character_id=$1", &[&target, &value]).await?;
    Ok(())
}

pub async fn titles(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Vec<Title>, crate::Error> {
    Ok(ex.query("SELECT title_id, name, roles, grantable_roles, roles_hq, grantable_hq, roles_base, grantable_base, roles_other, grantable_other
             FROM game.corp_titles WHERE corporation_id = $1", &[&corp]).await?.iter().map(Title::from_row).collect())
}
pub async fn holders(ex: &(impl Executor + ?Sized), corp: i64, mask: i64, active: bool) -> Result<Vec<i64>, crate::Error> {
    let sql = if active {
        "SELECT character_id FROM game.characters WHERE corporation_id = $1 AND corp_title_mask & $2 <> 0 AND NOT deleted ORDER BY character_id"
    } else {
        "SELECT character_id FROM game.characters WHERE corporation_id = $1 AND corp_title_mask & $2 <> 0 ORDER BY character_id"
    };
    Ok(ex.query(sql, &[&corp, &mask]).await?.iter().map(|r| CharacterId::from_row(r).character_id).collect())
}
pub struct HolderMask { pub character: i64, pub mask: i64 }
impl HolderMask {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { character: row.get("character_id"), mask: row.get("corp_title_mask") }
    }
}
pub async fn holder_masks(ex: &(impl Executor + ?Sized), characters: &[i64]) -> Result<Vec<HolderMask>, crate::Error> {
    Ok(ex.query("SELECT character_id,corp_title_mask FROM game.characters WHERE character_id=ANY($1) ORDER BY character_id", &[&characters]).await?
        .iter().map(HolderMask::from_row).collect())
}
pub async fn save_titles(ex: &(impl Executor + ?Sized), corp: i64, titles: Vec<Title>) -> Result<(), crate::Error> {
    for t in &titles {
        ex.execute("INSERT INTO game.corp_titles (corporation_id, title_id, name, roles, grantable_roles, roles_hq, grantable_hq, roles_base, grantable_base, roles_other, grantable_other)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                 ON CONFLICT (corporation_id, title_id) DO UPDATE SET name = $3, roles = $4, grantable_roles = $5, roles_hq = $6, grantable_hq = $7,
                     roles_base = $8, grantable_base = $9, roles_other = $10, grantable_other = $11", &[&corp, &t.title_id, &t.name, &t.roles, &t.grantable_roles, &t.roles_hq, &t.grantable_hq, &t.roles_base, &t.grantable_base, &t.roles_other, &t.grantable_other]).await?;
    }
    Ok(())
}
pub async fn delete_title(ex: &(impl Executor + ?Sized), corp: i64, title: i64) -> Result<(), crate::Error> {
    ex.execute("DELETE FROM game.corp_titles WHERE corporation_id = $1 AND title_id = $2", &[&corp, &title]).await?;
    ex.execute("UPDATE game.characters SET corp_title_mask = corp_title_mask & ~$2 WHERE corporation_id = $1 AND corp_title_mask & $2 <> 0", &[&corp, &title]).await?;
    Ok(())
}
pub struct CeoCandidate {
    pub character_id: i64,
    pub race_id: i32,
    pub clone_grade: Option<i16>,
    pub grace_until: Option<i64>,
}
impl CeoCandidate {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { character_id: row.get("character_id"), race_id: row.get("race_id"),
            clone_grade: row.get("clone_grade"), grace_until: row.get("grace_until") }
    }
}
pub async fn potential_ceos(ex: &(impl Executor + ?Sized), corp: i64, ceo: i64) -> Result<Vec<CeoCandidate>, crate::Error> {
    Ok(ex.query("SELECT ch.character_id,ch.race_id,g.grade AS clone_grade,g.grace_until
             FROM game.characters ch LEFT JOIN game.account_clone_grades g ON g.user_id=ch.user_id
             WHERE ch.corporation_id = $1 AND ch.character_id <> $2 AND NOT ch.deleted AND NOT ch.corp_block_roles
             ORDER BY ch.character_id", &[&corp, &ceo]).await?.iter().map(CeoCandidate::from_row).collect())
}
pub async fn transfer_ceo(ex: &(impl Executor + ?Sized), corp: i64, old: i64, next: i64, roles: [i64; 4]) -> Result<bool, crate::Error> {
    if ex.execute("UPDATE game.corporations SET ceo_id=$3 WHERE corporation_id=$1 AND ceo_id=$2 AND NOT deleted", &[&corp,&old,&next]).await? != 1 { return Ok(false); }
    let mut writes = [(old, [infinity_core::consts::ROLE_DIRECTOR, 0, 0, 0]), (next, roles)];
    writes.sort_by_key(|(id, _)| *id);
    for (id, masks) in writes {
        if ex.execute("UPDATE game.characters SET corp_roles=$3,corp_roles_hq=$4,corp_roles_base=$5,corp_roles_other=$6 WHERE character_id=$1 AND corporation_id=$2", &[&id,&corp,&masks[0],&masks[1],&masks[2],&masks[3]]).await? != 1 { return Ok(false); }
    }
    Ok(true)
}
pub async fn info(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Option<Info>, crate::Error> {
    Ok(ex.query_opt("SELECT ch.corporation_id, co.alliance_id, ch.corp_title, ch.corp_title_mask FROM game.characters ch
             LEFT JOIN game.corporations co ON co.corporation_id = ch.corporation_id WHERE ch.character_id = $1", &[&char_id]).await?.as_ref().map(Info::from_row))
}
pub async fn title_names(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Vec<TitleName>, crate::Error> {
    Ok(ex.query("SELECT title_id, name FROM game.corp_titles WHERE corporation_id = $1", &[&corp]).await?.iter().map(TitleName::from_row).collect())
}
