//! Durable identities and committed encounter progress for activity dungeons.
//! The exploration consumer supplies immutable room and wave definitions; this
//! module owns only game.dungeon_instances, dungeon_instance_waves and members.
//! It neither runs combat nor publishes a scene. UUIDs use their canonical text.
use crate::{Error, Executor};
use tokio_postgres::Row;

#[derive(Clone)]
pub struct Instance {
    pub activity_id: String,
    pub site_id: i64,
    pub owner_id: i64,
    pub system_id: i64,
    pub template_id: i64,
    pub content_version: String,
    pub expires_at: i64,
    pub entered_at: Option<i64>,
    pub terminal: Option<String>,
    pub generation: i64,
    pub active_rooms: Vec<i64>,
}
impl Instance {
    fn from_row(row: &Row) -> Self {
        Self { activity_id: row.get("activity_id"), site_id: row.get("site_id"), owner_id: row.get("owner_id"),
            system_id: row.get("system_id"), template_id: row.get("template_id"), content_version: row.get("content_version"),
            expires_at: row.get("expires_at"), entered_at: row.get("entered_at"), terminal: row.get("terminal"),
            generation: row.get("generation"), active_rooms: row.get("active_rooms") }
    }
}
const COLUMNS: &str = "activity_id,site_id,owner_id,system_id,template_id,content_version,expires_at,entered_at,terminal,generation,active_rooms";

pub async fn insert(ex: &(impl Executor + ?Sized), instance: &Instance) -> Result<(), Error> {
    ex.execute("INSERT INTO game.dungeon_instances (activity_id,site_id,owner_id,system_id,template_id,content_version,expires_at) VALUES ($1,$2,$3,$4,$5,$6,$7)",
        &[&instance.activity_id,&instance.site_id,&instance.owner_id,&instance.system_id,&instance.template_id,&instance.content_version,&instance.expires_at]).await?;
    Ok(())
}
pub async fn get(ex: &(impl Executor + ?Sized), activity: &str) -> Result<Option<Instance>, Error> {
    Ok(ex.query_opt(&format!("SELECT {COLUMNS} FROM game.dungeon_instances WHERE activity_id=$1"), &[&activity]).await?.as_ref().map(Instance::from_row))
}
pub async fn for_system(ex: &(impl Executor + ?Sized), system: i64) -> Result<Vec<Instance>, Error> {
    Ok(ex.query(&format!("SELECT {COLUMNS} FROM game.dungeon_instances WHERE system_id=$1 ORDER BY site_id"), &[&system]).await?.iter().map(Instance::from_row).collect())
}
pub async fn enter(ex: &(impl Executor + ?Sized), site: i64, room: i64, at: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.dungeon_instances SET entered_at=COALESCE(entered_at,$3), active_rooms=CASE WHEN $2=ANY(active_rooms) THEN active_rooms ELSE array_append(active_rooms,$2) END WHERE site_id=$1 AND terminal IS NULL AND expires_at>$3", &[&site,&room,&at]).await? == 1)
}
pub async fn expire(ex: &(impl Executor + ?Sized), activity: &str, at: i64) -> Result<Option<Instance>, Error> {
    ex.execute("UPDATE game.dungeon_instances SET terminal='expired',terminal_at=$2,generation=generation+1 WHERE activity_id=$1 AND terminal IS NULL", &[&activity,&at]).await?;
    get(ex, activity).await
}

#[derive(Clone)]
pub struct Wave { pub key: String, pub room: i64, pub started: bool, pub cleared: bool }
impl Wave {
    fn from_row(row: &Row) -> Self { Self { key: row.get("wave_key"), room: row.get("room_id"), started: row.get("started"), cleared: row.get("cleared") } }
}
pub async fn insert_wave(ex: &(impl Executor + ?Sized), site: i64, key: &str, room: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.dungeon_instance_waves (site_id,wave_key,room_id) VALUES ($1,$2,$3)", &[&site,&key,&room]).await?;
    Ok(())
}
pub async fn waves(ex: &(impl Executor + ?Sized), site: i64) -> Result<Vec<Wave>, Error> {
    Ok(ex.query("SELECT wave_key,room_id,started,cleared FROM game.dungeon_instance_waves WHERE site_id=$1 ORDER BY wave_key", &[&site]).await?.iter().map(Wave::from_row).collect())
}
pub async fn start_wave(ex: &(impl Executor + ?Sized), site: i64, key: &str) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.dungeon_instance_waves w SET started=true FROM game.dungeon_instances i WHERE w.site_id=$1 AND w.wave_key=$2 AND i.site_id=w.site_id AND i.terminal IS NULL AND NOT w.cleared", &[&site,&key]).await? == 1)
}

#[derive(Clone)]
pub struct Member {
    pub npc_id: i64, pub site_id: i64, pub wave_key: String, pub type_id: i32,
    pub pos: [f64; 3], pub health: [f64; 3], pub dead: bool,
}
impl Member {
    fn from_row(row: &Row) -> Self {
        Self { npc_id: row.get("npc_id"), site_id: row.get("site_id"), wave_key: row.get("wave_key"), type_id: row.get("type_id"),
            pos: [row.get("x"),row.get("y"),row.get("z")], health: [row.get("shield"),row.get("armor"),row.get("hull")], dead: row.get("dead") }
    }
}
pub async fn insert_member(ex: &(impl Executor + ?Sized), member: &Member) -> Result<(), Error> {
    ex.execute("INSERT INTO game.dungeon_instance_members (npc_id,site_id,wave_key,type_id,x,y,z) VALUES ($1,$2,$3,$4,$5,$6,$7)",
        &[&member.npc_id,&member.site_id,&member.wave_key,&member.type_id,&member.pos[0],&member.pos[1],&member.pos[2]]).await?;
    Ok(())
}
pub async fn members(ex: &(impl Executor + ?Sized), site: i64) -> Result<Vec<Member>, Error> {
    Ok(ex.query("SELECT npc_id,site_id,wave_key,type_id,x,y,z,shield,armor,hull,dead FROM game.dungeon_instance_members WHERE site_id=$1 ORDER BY npc_id", &[&site]).await?.iter().map(Member::from_row).collect())
}
/// Shares the authoritative NPC death transaction. A removed body is not a kill.
pub async fn killed(ex: &(impl Executor + ?Sized), npc: i64, natural: bool, at: i64) -> Result<(), Error> {
    if !natural { return Ok(()); }
    let Some(row) = ex.query_opt("UPDATE game.dungeon_instance_members SET dead=true WHERE npc_id=$1 AND NOT dead RETURNING site_id,wave_key", &[&npc]).await? else { return Ok(()) };
    struct Target { site: i64, wave: String }
    let target = Target { site: row.get("site_id"), wave: row.get("wave_key") };
    ex.execute("UPDATE game.dungeon_instance_waves w SET cleared=true WHERE site_id=$1 AND wave_key=$2 AND NOT EXISTS (SELECT 1 FROM game.dungeon_instance_members m WHERE m.site_id=w.site_id AND m.wave_key=w.wave_key AND NOT m.dead)", &[&target.site,&target.wave]).await?;
    ex.execute("UPDATE game.dungeon_instances i SET terminal='completed',terminal_at=$2,generation=generation+1 WHERE site_id=$1 AND terminal IS NULL AND expires_at>$2 AND NOT EXISTS (SELECT 1 FROM game.dungeon_instance_waves w WHERE w.site_id=i.site_id AND NOT w.cleared) AND EXISTS (SELECT 1 FROM game.dungeon_instance_waves w WHERE w.site_id=i.site_id)", &[&target.site,&at]).await?;
    Ok(())
}
pub async fn is_complete(ex: &(impl Executor + ?Sized), activity: &str) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT site_id FROM game.dungeon_instances i WHERE activity_id=$1 AND terminal='completed' AND NOT EXISTS (SELECT 1 FROM game.dungeon_instance_waves w WHERE w.site_id=i.site_id AND NOT w.cleared)", &[&activity]).await?.is_some())
}
/// Batched by the existing space snapshot; stale captures never resurrect a kill.
pub async fn checkpoint(ex: &(impl Executor + ?Sized), members: &[Member]) -> Result<(), Error> {
    if members.is_empty() { return Ok(()); }
    let ids: Vec<_> = members.iter().map(|m| m.npc_id).collect();
    let xs: Vec<_> = members.iter().map(|m| m.pos[0]).collect();
    let ys: Vec<_> = members.iter().map(|m| m.pos[1]).collect();
    let zs: Vec<_> = members.iter().map(|m| m.pos[2]).collect();
    let shields: Vec<_> = members.iter().map(|m| m.health[0]).collect();
    let armors: Vec<_> = members.iter().map(|m| m.health[1]).collect();
    let hulls: Vec<_> = members.iter().map(|m| m.health[2]).collect();
    ex.execute("UPDATE game.dungeon_instance_members m SET x=v.x,y=v.y,z=v.z,shield=v.shield,armor=v.armor,hull=v.hull FROM unnest($1::bigint[],$2::float8[],$3::float8[],$4::float8[],$5::float8[],$6::float8[],$7::float8[]) v(id,x,y,z,shield,armor,hull) WHERE m.npc_id=v.id AND NOT m.dead", &[&ids,&xs,&ys,&zs,&shields,&armors,&hulls]).await?;
    Ok(())
}

pub async fn completed_at(ex: &(impl Executor + ?Sized), activity: &str) -> Result<Option<i64>, Error> {
    struct Completed { at: i64 }
    Ok(ex.query_opt("SELECT terminal_at FROM game.dungeon_instances WHERE activity_id=$1 AND terminal='completed'", &[&activity]).await?
        .map(|row| Completed { at: row.get("terminal_at") }).map(|row| row.at))
}
