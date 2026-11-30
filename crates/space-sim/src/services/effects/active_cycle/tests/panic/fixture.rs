use super::{content_fixture, note, start_content, teardown, ContentHost, InSpace};

pub(super) struct Scene {
    host: ContentHost,
    spaces: Vec<InSpace>,
    receivers: Vec<crate::services::tests::fixture::ShipFixture>,
    fields: Vec<(i64, i64)>,
    error: Option<String>,
}

impl Scene {
    /// The host root exists before any source. Owning `first` is not fallible.
    pub(super) fn open() -> Self {
        Self { host: content_fixture(), spaces: Vec::new(), receivers: Vec::new(), fields: Vec::new(), error: None }
    }

    pub(super) fn adopt(&mut self, space: InSpace) -> usize {
        self.spaces.push(space);
        self.spaces.len() - 1
    }

    pub(super) fn adopt_receiver(&mut self, fixture: crate::services::tests::fixture::ShipFixture) {
        self.receivers.push(fixture);
    }

    pub(super) async fn start(&self, db: &crate::db::Db, sde: &std::sync::Arc<infinity_sde::Sde>) {
        start_content(&self.host, db, sde, &self.spaces[0].client.world).await;
    }

    pub(super) fn world(&self) -> Option<std::sync::Arc<crate::space::World>> { self.spaces.first().map(|space| space.client.world.clone()) }
    pub(super) fn system(&self) -> Option<i64> { self.spaces.first().map(|space| space.system) }
    pub(super) fn space(&mut self) -> &mut InSpace { &mut self.spaces[0] }
    pub(super) fn at(&mut self, index: usize) -> &mut InSpace { &mut self.spaces[index] }
    pub(super) fn own_field(&mut self, system: i64, field: i64) { self.fields.push((system, field)); }

    /// Content rows, exact owned fields, and every source. An empty scene still
    /// drops the host. Cleanup errors stay beside the original body panic.
    pub(super) async fn close(mut self, db: &crate::db::Db, body: Result<(), Box<dyn std::any::Any + Send>>) {
        let version = self.host.version.clone();
        if let Err(error) = db.execute("DELETE FROM game.lua_content_activations WHERE namespace=$1 AND version=$2", &[&"industrial_invulnerability", &version]).await { note(&mut self.error, "content activation", error); }
        if let Err(error) = db.execute("DELETE FROM game.lua_content_versions WHERE namespace=$1 AND version=$2", &[&"industrial_invulnerability", &version]).await { note(&mut self.error, "content version", error); }
        let world = self.world();
        let root = std::mem::take(&mut self.host.root);
        drop(std::mem::replace(&mut self.host, ContentHost { root: std::path::PathBuf::new(), version: String::new() }));
        if !root.as_os_str().is_empty() {
            if let Err(error) = std::fs::remove_dir_all(&root) { note(&mut self.error, "host root", error); }
        }
        if let Some(world) = &world {
            for receiver in &self.receivers { crate::services::fleets::lifecycle::leave(world, receiver.character); }
            for space in &self.spaces { crate::services::fleets::lifecycle::leave(world, space.fixture.character); }
        }
        if let Some(world) = &world {
            for (system, field) in &self.fields {
                match db.query("SELECT asteroid_id FROM game.asteroids WHERE system_id=$1 AND field_id=$2", &[system, field]).await {
                    Ok(rows) => for row in rows {
                        if let Err(error) = crate::services::drones::tests::resources::remove_fixture_rock(db, &world, *system, *field, row.get("asteroid_id")).await { note(&mut self.error, "rock", error); }
                    },
                    Err(error) => note(&mut self.error, "rock query", error),
                }
                if let Err(error) = db.execute("DELETE FROM game.asteroid_fields WHERE system_id=$1 AND field_id=$2", &[system, field]).await { note(&mut self.error, "field", error); }
            }
        }
        for receiver in self.receivers {
            if let Some(world) = &world {
                if let Some(system) = self.spaces.first().map(|space| space.system) {
                    for &item in &receiver.items { world.remove_ball(system, item).await; }
                }
            }
            if let Err(error) = crate::services::tests::fixture::cleanup_ship(db, world.as_deref(), receiver).await { note(&mut self.error, "receiver", error); }
        }
        for space in self.spaces { if let Err(panic) = crate::tests::catch_scenario(teardown(db, space)).await { note(&mut self.error, "teardown", panic); } }
        match (body, self.error) {
            (Err(panic), Some(cleanup)) => panic!("scenario {panic:?}; cleanup {cleanup}"),
            (Err(panic), None) => std::panic::resume_unwind(panic),
            (Ok(()), Some(cleanup)) => panic!("cleanup failed: {cleanup}"),
            (Ok(()), None) => {}
        }
    }
}
