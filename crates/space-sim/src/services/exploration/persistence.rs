//! Exploration row projection and version binding. SQL remains in the shared DAO;
//! ordinary saves preserve coordinates, scanner identity and claimed-container facts.
use super::*;
// ---------------------------------------------------------------- persistence

pub(super) fn site_from_row(s: infinity_storage::dao::exploration::Site) -> Site {
    Site {
        id: s.id, system: s.system, target: s.target,
        kind: if s.kind == 0 { Kind::Anomaly } else { Kind::Signature },
        strength_attr: s.strength_attr, ease: s.ease, dungeon_id: s.dungeon_id,
        name_id: s.name_id, archetype: s.archetype, faction: s.faction,
        difficulty: s.difficulty, pos: s.pos, overlay_pos: s.overlay_pos,
        deviation: s.deviation, in_space: s.in_space, containers: s.containers,
        hacked: s.hacked,
        content_version: s.content_version,
        run: dungeons::Run::default(),
        wormhole: s.wormhole.map(|w| Wormhole {
            type_id: w.type_id, dest_system: w.dest_system, dest_class: w.dest_class,
            other: w.other, born: w.born, life_minutes: w.life_minutes,
            mass_max: w.mass_max, mass_used: w.mass_used, jump_mass: w.jump_mass, nebula: w.nebula,
        }),
        npcs: None,
    }
}

pub(super) async fn save_site(db: &(impl Executor + ?Sized), s: &Site) -> Result<(), CallError> {
    let site = infinity_storage::dao::exploration::SiteWrite {
        id: s.id, system: s.system, target: &s.target,
        kind: if s.kind == Kind::Anomaly { 0 } else { 1 },
        strength_attr: s.strength_attr, ease: s.ease, dungeon_id: s.dungeon_id,
        name_id: s.name_id, archetype: s.archetype, faction: s.faction,
        difficulty: s.difficulty, pos: s.pos, overlay_pos: s.overlay_pos,
        deviation: s.deviation, in_space: s.in_space, containers: s.containers.as_deref(),
        hacked: &s.hacked,
        content_version: s.content_version.as_deref(),
        wormhole: s.wormhole.as_ref().map(|w| infinity_storage::dao::exploration::Wormhole {
            type_id: w.type_id, dest_system: w.dest_system, dest_class: w.dest_class,
            other: w.other, born: w.born, life_minutes: w.life_minutes,
            mass_max: w.mass_max, mass_used: w.mass_used, jump_mass: w.jump_mass, nebula: w.nebula,
        }),
    };
    infinity_storage::dao::exploration::save_site(db, &site).await.map_err(db_err)
}

/// Save a site's current in-memory state.
pub(super) async fn persist(db: &Db, site_id: i64) -> Result<(), CallError> {
    let site = state().sites.get(&site_id).cloned();
    match site {
        Some(s) => save_site(db, &s).await,
        None => Ok(()),
    }
}

pub(super) async fn delete_site(db: &(impl Executor + ?Sized), site_id: i64) -> Result<(), CallError> {
    infinity_storage::dao::exploration::delete_site(db, site_id).await.map_err(db_err)
}
