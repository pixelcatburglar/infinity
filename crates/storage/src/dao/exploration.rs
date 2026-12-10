//! Exploration site, wormhole, scan and probe persistence, including site position repair.
//! The owning services support `eve/client/script/parklife`; this DAO has no wire contract.
//! Uses `game.exploration_sites`, `game.exploration_scanned`, `game.exploration_systems`,
//! `game.agent_missions`, `game.asteroids`, `game.items` and `game.module_charges`.
//! Loot prices are static data read from `Sde`, never queried at runtime.
//! Simulation, policy, transactions and notifications remain with callers.
use crate::Executor;
use crate::Error;
use tokio_postgres::Row;
pub mod hacking;
pub mod site_containers;

struct SiteId { site_id: i64 }
impl SiteId { fn from_row(r: &Row) -> Self { Self { site_id: r.get("site_id") } } }
struct ModuleFlag { flag_id: i32 }
impl ModuleFlag { fn from_row(r: &Row) -> Self { Self { flag_id: r.get("flag_id") } } }
struct Quantity { quantity: i64 }
impl Quantity { fn from_row(r: &Row) -> Self { Self { quantity: r.get("quantity") } } }
struct ItemId { item_id: i64 }
impl ItemId { fn from_row(r: &Row) -> Self { Self { item_id: r.get("item_id") } } }

const SITE_COLUMNS: &str = "site_id, system_id, target, kind, strength_attr, ease, dungeon_id, name_id, archetype, faction, difficulty,
    x, y, z, overlay_x, overlay_y, overlay_z, deviation, in_space, containers, hacked,
    wh_type, wh_dest_system, wh_dest_class, wh_other, wh_born, wh_life_minutes, wh_mass_max, wh_mass_used, wh_jump_mass, wh_nebula, content_version";

pub const EXPLORATION_SITES_TABLE: &str = "game.exploration_sites";
pub const AGENT_MISSIONS_TABLE: &str = "game.agent_missions";

pub struct RepairRow { pub id: String, pub system: i64, pub old: [f64; 3] }
impl RepairRow { fn from_row(r: &Row) -> Self { Self { id: r.get("id"), system: r.get("system_id"), old: [r.get("x"), r.get("y"), r.get("z")] } } }
pub async fn repair_rows(ex: &(impl Executor + ?Sized), exploration: bool) -> Result<Vec<RepairRow>, Error> {
    let sql = if exploration {
        "SELECT site_id::text AS id, system_id, x, y, z FROM game.exploration_sites"
    } else {
        "SELECT (character_id, agent_id)::text AS id, system_id, x, y, z FROM game.agent_missions"
    };
    Ok(ex.query(sql, &[]).await?.iter().map(RepairRow::from_row).collect())
}
pub async fn move_exploration(ex: &(impl Executor + ?Sized), site: i64, delta: [f64; 3]) -> Result<(), Error> {
    ex.execute("UPDATE game.exploration_sites SET x = x + $2, y = y + $3, z = z + $4,
                                overlay_x = overlay_x + $2, overlay_y = overlay_y + $3, overlay_z = overlay_z + $4 WHERE site_id = $1", &[&site, &delta[0], &delta[1], &delta[2]]).await?;
    ex.execute("UPDATE game.asteroids SET x = x + $2, y = y + $3, z = z + $4 WHERE field_id = $1", &[&site, &delta[0], &delta[1], &delta[2]]).await?; Ok(())
}
pub async fn move_mission(ex: &(impl Executor + ?Sized), id: &str, delta: [f64; 3]) -> Result<(), Error> { ex.execute("UPDATE game.agent_missions SET x = x + $2, y = y + $3, z = z + $4 WHERE (character_id, agent_id)::text = $1", &[&id, &delta[0], &delta[1], &delta[2]]).await?; Ok(()) }

pub struct Wormhole { pub type_id: i32, pub dest_system: i64, pub dest_class: i64, pub other: i64, pub born: i64, pub life_minutes: f64, pub mass_max: f64, pub mass_used: f64, pub jump_mass: f64, pub nebula: i64 }
pub struct Site { pub id: i64, pub system: i64, pub target: String, pub kind: i16, pub strength_attr: i64, pub ease: f64, pub dungeon_id: Option<i64>, pub name_id: Option<i64>, pub archetype: Option<i64>, pub faction: Option<i64>, pub difficulty: i64, pub pos: [f64; 3], pub overlay_pos: [f64; 3], pub deviation: f64, pub in_space: bool, pub containers: Option<Vec<i64>>, pub hacked: Vec<i64>, pub wormhole: Option<Wormhole>, pub content_version: Option<String> }

pub struct SiteWrite<'a> { pub id: i64, pub system: i64, pub target: &'a str, pub kind: i16, pub strength_attr: i64, pub ease: f64, pub dungeon_id: Option<i64>, pub name_id: Option<i64>, pub archetype: Option<i64>, pub faction: Option<i64>, pub difficulty: i64, pub pos: [f64; 3], pub overlay_pos: [f64; 3], pub deviation: f64, pub in_space: bool, pub containers: Option<&'a [i64]>, pub hacked: &'a [i64], pub wormhole: Option<Wormhole>, pub content_version: Option<&'a str> }
impl Site {
    fn from_row(r: &Row) -> Self {
        let wormhole = r.get::<_, Option<i32>>("wh_type").map(|type_id| Wormhole {
            type_id, dest_system: r.get("wh_dest_system"), dest_class: r.get("wh_dest_class"), other: r.get("wh_other"), born: r.get("wh_born"), life_minutes: r.get("wh_life_minutes"), mass_max: r.get("wh_mass_max"), mass_used: r.get("wh_mass_used"), jump_mass: r.get("wh_jump_mass"), nebula: r.get::<_, Option<i64>>("wh_nebula").unwrap_or(0),
        });
        Self { id: r.get("site_id"), system: r.get("system_id"), target: r.get("target"), kind: r.get("kind"), strength_attr: r.get("strength_attr"), ease: r.get("ease"), dungeon_id: r.get("dungeon_id"), name_id: r.get("name_id"), archetype: r.get("archetype"), faction: r.get("faction"), difficulty: r.get("difficulty"), pos: [r.get("x"), r.get("y"), r.get("z")], overlay_pos: [r.get("overlay_x"), r.get("overlay_y"), r.get("overlay_z")], deviation: r.get("deviation"), in_space: r.get("in_space"), containers: r.get("containers"), hacked: r.get("hacked"), wormhole, content_version: r.get("content_version") }
    }
}
pub async fn sites(ex: &(impl Executor + ?Sized), system: i64) -> Result<Vec<Site>, Error> { Ok(ex.query(&format!("SELECT {SITE_COLUMNS} FROM game.exploration_sites WHERE system_id = $1"), &[&system]).await?.iter().map(Site::from_row).collect()) }
pub async fn lock_site(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<Site>, Error> { Ok(ex.query_opt(&format!("SELECT {SITE_COLUMNS} FROM game.exploration_sites WHERE site_id = $1 FOR UPDATE"), &[&id]).await?.as_ref().map(Site::from_row)) }
/// New sites start with a known empty mandatory set until first materialization.
/// Legacy NULL means unknown: ordinary saves never infer its original targets.
pub async fn save_site(ex: &(impl Executor + ?Sized), s: &SiteWrite<'_>) -> Result<(), Error> {
    let w = s.wormhole.as_ref();
    ex.execute(&format!("INSERT INTO game.exploration_sites ({SITE_COLUMNS}, mandatory_containers)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21,
                         $22, $23, $24, $25, $26, $27, $28, $29, $30, $31, $32, COALESCE($20, '{{}}'::bigint[]))
                 ON CONFLICT (site_id) DO UPDATE SET in_space = EXCLUDED.in_space, containers = EXCLUDED.containers,
                     mandatory_containers = CASE WHEN cardinality(game.exploration_sites.mandatory_containers) = 0
                         THEN COALESCE(EXCLUDED.containers, game.exploration_sites.mandatory_containers)
                         ELSE game.exploration_sites.mandatory_containers END"), &[
        &s.id, &s.system, &s.target, &s.kind, &s.strength_attr, &s.ease, &s.dungeon_id, &s.name_id, &s.archetype, &s.faction, &s.difficulty,
        &s.pos[0], &s.pos[1], &s.pos[2], &s.overlay_pos[0], &s.overlay_pos[1], &s.overlay_pos[2], &s.deviation, &s.in_space, &s.containers, &s.hacked,
        &w.map(|w| w.type_id), &w.map(|w| w.dest_system), &w.map(|w| w.dest_class), &w.map(|w| w.other), &w.map(|w| w.born), &w.map(|w| w.life_minutes), &w.map(|w| w.mass_max), &w.map(|w| w.mass_used), &w.map(|w| w.jump_mass), &w.map(|w| w.nebula),
        &s.content_version,
    ]).await?; Ok(())
}
/// Bind an old row once without moving it or overwriting any player fact.
pub async fn bind_content(ex: &(impl Executor + ?Sized), site: i64, version: &str) -> Result<String, Error> {
    let row = ex.query_one("UPDATE game.exploration_sites SET content_version = COALESCE(content_version, $2)
        WHERE site_id = $1 AND dungeon_id IS NOT NULL RETURNING content_version", &[&site, &version]).await?;
    Ok(row.get("content_version"))
}
/// Claim one current site container without overwriting another completed hack.
pub async fn claim_hacked_container(ex: &(impl Executor + ?Sized), site_id: i64, container_id: i64) -> Result<Option<Site>, Error> {
    Ok(ex.query_opt(&format!("UPDATE game.exploration_sites SET hacked = array_append(hacked, $2)
        WHERE site_id = $1 AND $2 = ANY(containers) AND NOT ($2 = ANY(hacked))
        AND (mandatory_containers IS NULL OR $2=ANY(mandatory_containers))
        RETURNING {SITE_COLUMNS}"), &[&site_id, &container_id]).await?.as_ref().map(Site::from_row))
}

/// Successful required-object contributors are domain state, not progress deliveries.
/// Call after claiming a hack or accepting an NPC death, in that same transaction.
pub async fn add_successful_participants(ex: &(impl Executor + ?Sized), site: i64, characters: &[i64]) -> Result<(), Error> {
    ex.execute("UPDATE game.exploration_sites SET successful_participants = ARRAY(
        SELECT DISTINCT character_id FROM unnest(successful_participants || $2::bigint[]) AS character_id ORDER BY character_id)
        WHERE site_id = $1 AND completed_at IS NULL", &[&site, &characters]).await?;
    Ok(())
}

/// Derived by services from the site's retained dungeon, never active content.
pub enum CompletionRule { Combat, All, Any, Required(Vec<i64>) }
impl CompletionRule {
    pub fn accepts(&self,original:&[i64],hacked:&[i64])->bool {
        match self {
            Self::Combat=>true,
            Self::All=>!original.is_empty() && original.iter().all(|id|hacked.contains(id)),
            Self::Any=>original.iter().any(|id|hacked.contains(id)),
            Self::Required(ids)=>!ids.is_empty() && ids.iter().all(|id|original.contains(id) && hacked.contains(id)),
        }
    }
}

/// The caller proves the site's real terminal; this guarded transition fences
/// concurrent final objectives and freezes the durable participant set.
pub async fn complete_site(ex: &(impl Executor + ?Sized), site: i64, at: i64, rule:&CompletionRule) -> Result<Option<Vec<i64>>, Error> {
    let (mode,required):(i32,&[i64])=match rule {
        CompletionRule::Combat=>(0,&[]),CompletionRule::All=>(1,&[]),
        CompletionRule::Any=>(2,&[]),CompletionRule::Required(ids)=>(3,ids),
    };
    Ok(ex.query_opt("UPDATE game.exploration_sites SET completed_at = $2
        WHERE site_id = $1 AND completed_at IS NULL AND cardinality(successful_participants) > 0
        AND ($3::integer=0 OR (cardinality(mandatory_containers)>0 AND CASE $3::integer
            WHEN 1 THEN hacked @> mandatory_containers
            WHEN 2 THEN hacked && mandatory_containers
            WHEN 3 THEN cardinality($4::bigint[])>0 AND mandatory_containers @> $4::bigint[] AND hacked @> $4::bigint[]
            ELSE false END))
        RETURNING successful_participants", &[&site, &at, &mode, &required]).await?.map(|row| row.get("successful_participants")))
}

/// Read once at a content terminal callback, never on an actor tick.
pub async fn is_complete(ex:&(impl Executor+?Sized),site:i64)->Result<bool,Error> {
    Ok(ex.query_opt("SELECT completed_at IS NOT NULL AS completed FROM game.exploration_sites WHERE site_id=$1",
        &[&site]).await?.is_some_and(|row|row.get::<_,bool>("completed")))
}
pub async fn delete_site(ex: &(impl Executor + ?Sized), site_id: i64) -> Result<(), Error> {
    ex.execute("DELETE FROM game.exploration_sites WHERE site_id = $1", &[&site_id]).await?;
    ex.execute("DELETE FROM game.exploration_scanned WHERE site_id = $1", &[&site_id]).await?; Ok(())
}
pub async fn delete_sites(ex: &(impl Executor + ?Sized), ids: &mut Vec<i64>) -> Result<(), Error> {
    ids.sort_unstable();
    ids.dedup();
    for &id in ids.iter() {
        delete_site(ex, id).await?;
    }
    Ok(())
}

/// Update only the captured connection budget; ordinary scene saves never own mass.
pub async fn spend_wormhole_mass(ex: &(impl Executor + ?Sized), id: i64, other: i64, used: f64, mass: f64, now: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.exploration_sites SET wh_mass_used = wh_mass_used + $4
        WHERE site_id = $1 AND wh_other = $2 AND wh_mass_used = $3
        AND wh_mass_used < wh_mass_max AND $4 <= wh_jump_mass
        AND wh_born + (wh_life_minutes * 60 * $6::bigint)::bigint > $5",
        &[&id, &other, &used, &mass, &now, &infinity_core::consts::FILETIME_SECOND]).await? == 1)
}
pub async fn is_scanned(ex: &(impl Executor + ?Sized), char_id: i64, site_id: i64) -> Result<bool, Error> { Ok(ex.query_opt("SELECT 1 FROM game.exploration_scanned WHERE character_id = $1 AND site_id = $2", &[&char_id, &site_id]).await?.is_some()) }
pub async fn mark_scanned(ex: &(impl Executor + ?Sized), char_id: i64, site_id: i64) -> Result<bool, Error> { Ok(ex.execute("INSERT INTO game.exploration_scanned (character_id, site_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[&char_id, &site_id]).await? == 1) }
pub async fn next_site_id(ex: &(impl Executor + ?Sized)) -> Result<i64, Error> {
    Ok(SiteId::from_row(&ex.query_one("SELECT nextval('game.exploration_site_seq') AS site_id", &[]).await?).site_id)
}
/// Reserve actual sequence values, not a predicted contiguous numeric range.
pub async fn reserve_site_ids(ex: &(impl Executor + ?Sized), count: i64) -> Result<Vec<i64>, Error> {
    let rows = ex.query("SELECT nextval('game.exploration_site_seq') AS site_id FROM generate_series(1, $1::bigint)", &[&count]).await?;
    Ok(rows.iter().map(|row| row.get("site_id")).collect())
}
pub async fn is_generated(ex: &(impl Executor + ?Sized), system: i64) -> Result<bool, Error> { Ok(ex.query_opt("SELECT 1 FROM game.exploration_systems WHERE system_id = $1", &[&system]).await?.is_some()) }
pub async fn mark_generated(ex: &(impl Executor + ?Sized), system: i64, now: i64) -> Result<(), Error> { ex.execute("INSERT INTO game.exploration_systems (system_id, generated_at) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[&system, &now]).await?; Ok(()) }
pub async fn module_flag(ex: &(impl Executor + ?Sized), module: i64, ship: i64) -> Result<Option<i32>, Error> { Ok(ex.query_opt("SELECT flag_id FROM game.items WHERE item_id = $1 AND location_id = $2", &[&module, &ship]).await?.as_ref().map(|r| ModuleFlag::from_row(r).flag_id)) }
pub async fn consume_probes(ex: &(impl Executor + ?Sized), ship: i64, flag: i32, type_id: i32, have: i64, take: i64) -> Result<Option<i64>, Error> {
    if take == have { Ok(ex.query_opt("DELETE FROM game.module_charges WHERE ship_id = $1 AND flag_id = $2 AND type_id = $3 AND quantity = $4 RETURNING quantity", &[&ship, &flag, &type_id, &have]).await?.map(|_| 0)) }
    else { Ok(ex.query_opt("UPDATE game.module_charges SET quantity = quantity - $4 WHERE ship_id = $1 AND flag_id = $2 AND type_id = $3 AND quantity >= $4 RETURNING quantity", &[&ship, &flag, &type_id, &take]).await?.as_ref().map(|r| Quantity::from_row(r).quantity)) }
}
pub async fn delete_container(ex: &(impl Executor + ?Sized), id: i64) -> Result<(), Error> { ex.execute("DELETE FROM game.items WHERE location_id = $1 OR item_id = $1", &[&id]).await?; Ok(()) }
pub async fn insert_container(ex: &(impl Executor + ?Sized), type_id: i32, system: i64, pos: [f64; 3]) -> Result<i64, Error> { Ok(ItemId::from_row(&ex.query_one("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton, x, y, z)
                 VALUES ($1, 1, $2, 0, 1, true, $3, $4, $5) RETURNING item_id", &[&type_id, &system, &pos[0], &pos[1], &pos[2]]).await?).item_id) }
pub async fn insert_loot(ex: &(impl Executor + ?Sized), type_id: i32, id: i64, quantity: i64) -> Result<(), Error> { ex.execute("INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity) VALUES ($1, 1, $2, 0, $3)", &[&type_id, &id, &quantity]).await?; Ok(()) }
pub struct Container { pub item_id: i64, pub type_id: i32, pub pos: [f64; 3] }
impl Container { fn from_row(r: &Row) -> Self { Self { item_id: r.get("item_id"), type_id: r.get("type_id"), pos: [r.get("x"), r.get("y"), r.get("z")] } } }
pub async fn containers(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<Vec<Container>, Error> { Ok(ex.query("SELECT item_id, type_id, x, y, z FROM game.items WHERE item_id = ANY($1) AND x IS NOT NULL", &[&ids]).await?.iter().map(Container::from_row).collect()) }
pub async fn set_container_owner(ex: &(impl Executor + ?Sized), container: i64, char_id: i64) -> Result<(), Error> { ex.execute("WITH changed AS (UPDATE game.items SET owner_id = $2 WHERE location_id = $1 RETURNING item_id, owner_id, singleton) DELETE FROM game.ship_skin_applications a USING changed c WHERE a.ship_item_id = c.item_id AND (a.character_id <> c.owner_id OR NOT c.singleton)", &[&container, &char_id]).await?; Ok(()) }
pub struct WormholeLocation { pub site_id: i64, pub system_id: i64 }
impl WormholeLocation { fn from_row(r: &Row) -> Self { Self { site_id: r.get("site_id"), system_id: r.get("system_id") } } }
pub async fn random_wormhole(ex: &(impl Executor + ?Sized)) -> Result<Option<WormholeLocation>, Error> { Ok(ex.query_opt("SELECT site_id, system_id FROM game.exploration_sites WHERE wh_type IS NOT NULL ORDER BY random() LIMIT 1", &[]).await?.as_ref().map(WormholeLocation::from_row)) }
