//! Cold actor preparation is independent of the process-level exploration loaded
//! flag. Every new actor receives all bound room envelopes before publication;
//! in-process site/wave facts and the NPC sleep payload are not regenerated.
use super::*;

pub(crate) struct Prepared {
    regions: Vec<(i64, Vec<[V3; 2]>)>,
    balls: Vec<(i64, Ball)>,
}
impl Prepared {
    pub(crate) fn install(self, actor: &mut crate::space::System) {
        actor.install_cold_dungeon_scene(self.regions, self.balls);
    }
}

pub(crate) async fn prepare(db: &Db, sde: &Sde, system: i64) -> Result<Prepared, CallError> {
    if !state().loaded.contains(&system) {
        let rows = infinity_storage::dao::exploration::sites(db, system).await.map_err(db_err)?;
        for row in rows {
            let mut site = site_from_row(row);
            if site.dungeon_id.is_some() && site.content_version.is_none() {
                bind_new(&mut site)?;
                site.content_version = Some(infinity_storage::dao::exploration::bind_content(db, site.id,
                    site.content_version.as_deref().ok_or_else(|| invalid("missing content binding"))?).await.map_err(db_err)?);
            }
            state().sites.entry(site.id).or_insert(site);
        }
    }
    let sites = system_sites(system);
    let mut prepared = Prepared { regions: Vec::new(), balls: Vec::new() };
    for mut site in sites {
        if site.dungeon_id.is_none() { continue; }
        let definition = definition(&site)?;
        if site.in_space && !site.run.instantiated {
            let (scenery, gates) = objects::scenery(&site, &definition)?;
            site.run.scenery = Arc::new(scenery);
            site.run.gates = gates;
            site.run.instantiated = true;
            if let Some(current) = state().sites.get_mut(&site.id) { current.run = site.run.clone(); }
        }
        prepared.regions.push((site.id, bounds(&site, &definition)));
        prepared.balls.extend(site.run.scenery.iter().cloned().map(|ball| (site.id, ball)));
        if definition.completion != model::Completion::Resources {
            if let Some(containers) = &site.containers {
                for row in infinity_storage::dao::exploration::containers(db, containers).await.map_err(db_err)? {
                    let ty = sde.types.get(row.type_id).ok_or_else(|| invalid(format!("stored container {} type {}", row.item_id, row.type_id)))?;
                    let security = if site.hacked.contains(&row.item_id) { 2 } else { 0 };
                    prepared.balls.push((site.id, site_ball(row.item_id, row.type_id, row.pos, ty.radius.unwrap_or(300.0) as f32, Some(security))));
                }
            }
        }
    }
    Ok(prepared)
}
