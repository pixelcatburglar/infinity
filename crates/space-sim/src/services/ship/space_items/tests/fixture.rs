//! Shared ordinary-transfer and wreck/container-release consumer fixtures.
use super::*;
use crate::services::{drones::tests::fixture::Fixture}; use infinity_service::call::{Call, CallResult};

pub(in crate::services::ship::space_items) struct CargoFixture { pub f: Fixture, pub commodity: i32, pub box_type: i32 }
impl CargoFixture {
    pub async fn new() -> Self {
        Box::pin(Self::with_hold_attributes(&[dogma::ATTR_FLEET_HANGAR_CAPACITY])).await
    }
    pub async fn with_hold_attributes(attributes: &[i32]) -> Self {
        let mut f = Box::pin(Fixture::real_system_with_hold_attributes(attributes)).await;
        let system = f.sde.map.system(f.system).unwrap();
        f.db.execute("UPDATE game.characters SET constellation_id=$2, region_id=$3 WHERE character_id=$1",
            &[&f.owner, &system.constellation_id.unwrap(), &system.region_id.unwrap()]).await.unwrap();
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        crate::services::tests::fixture::start_content_host(&config, &f.db, &f.sde, &f.world).await;
        f.client.session.apply(vec![("userid", Value::Int(f.account))]);
        let online = infinity_core::session::OnlineSession::from_session(&f.client.session).unwrap();
        f.world.set_online_session(f.owner, Some(online));
        let commodity = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MATERIAL)
            && ty.volume.is_some_and(|v| v > 0.0 && v < 1.0) && f.sde.is_tradable(ty.type_id)).unwrap().type_id;
        let box_type = f.sde.types.iter().filter(|ty| physical_type(&f.sde, ty.type_id) && !crate::services::inventory::secure::secure_type(&f.sde, ty.type_id) && ty.published == Some(true)
            && ty.capacity.is_some_and(|v| v > 0.0)).min_by(|a,b| a.volume.unwrap().total_cmp(&b.volume.unwrap())).unwrap().type_id;
        f.set(f.ship, dogma::ATTR_CAPACITY, 1e9).await;
        f.set(f.ship, dogma::ATTR_FLEET_HANGAR_CAPACITY, 1e9).await;
        Self { f, commodity, box_type }
    }
    pub async fn ship(&mut self, method: &str, args: &[Value]) -> CallResult {
        let params = Value::tuple([Value::Int(self.f.system), Value::Int(GROUP_SOLAR_SYSTEM)]);
        Box::pin(crate::services::dispatch(&mut self.f.client, &Call { request: None, service: "ship", method, args, kwargs: &Value::None,
            bound: true, bind_params: Some(&params) })).await
    }
    pub async fn inv(&mut self, parent: i64, method: &str, args: &[Value]) -> CallResult {
        let params = Value::tuple([Value::Int(parent)]);
        Box::pin(crate::services::dispatch(&mut self.f.client, &Call { request: None, service: crate::services::inventory::INVENTORY, method, args, kwargs: &Value::None,
            bound: true, bind_params: Some(&params) })).await
    }
    pub async fn item(&self, kind: i32, count: i64, flag: i32) -> i64 {
        self.f.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,$2,$3,$4,$5,false) RETURNING item_id",
            &[&kind,&self.f.owner,&self.f.ship,&flag,&count]).await.unwrap().get("item_id")
    }
    pub async fn row(&self, id: i64) -> Item {
        infinity_service::items::load_items(&self.f.db, &self.f.sde, ItemQuery::Id(id)).await.unwrap().pop().unwrap()
    }
    pub async fn root(&self, id: i64) -> SpaceItem { space_items::get(&self.f.db,id).await.unwrap().unwrap() }
    pub async fn jetcan(&self) -> SpaceItem {
        for root in space_items::in_system(&self.f.db,self.f.system).await.unwrap() {
            if root.kind == KIND_JETCAN && self.row(root.item_id).await.owner_id == self.f.owner { return root; }
        }
        panic!("fixture-owned jetcan")
    }
    pub async fn boxes(&mut self, count: i64, launch: i64) -> (i64, Vec<i64>) {
        let source = self.item(self.box_type,count,FLAG_CARGO).await;
        let answer = self.ship("Drop", &[Value::list([Value::tuple([Value::Int(source),Value::Int(launch)])]), Value::None, Value::Bool(false)]).await.unwrap();
        let Value::Dict(rows) = answer else { panic!("native Drop dictionary") };
        assert_eq!(rows.len(),1);
        assert_eq!(rows[0].0,Value::Int(source));
        let ids = rows[0].1.items().unwrap().iter().map(|v| v.as_int().expect("real unit ID, not error")).collect();
        (source,ids)
    }
    pub async fn empty(&self, root: i64) -> bool {
        assert!(self.f.world.after(self.f.system, 1000).await);
        self.f.world.ball(self.f.system,root).await.unwrap().slim.iter()
            .find(|(key,_)| *key == "isEmpty").unwrap().1 == Value::Bool(true)
    }
    pub async fn cleanup(self) { cleanup(self.f).await; }
}

/// Remove only this fixture's deployment dependents before its item rows.
pub(in crate::services::ship) async fn cleanup(f: Fixture) {
    let db = f.db.clone();
    let owner = f.owner;
    let deployments: Vec<i64> = db.query("SELECT deployment_id FROM game.space_item_state s JOIN game.items i USING(item_id) WHERE i.owner_id=$1 UNION SELECT deployment_id FROM game.deployable_terminal_receipts WHERE source_owner_id=$1", &[&owner]).await.unwrap().iter().map(|r|r.get("deployment_id")).collect();
    let jobs: Vec<String> = db.query("SELECT job_id FROM game.jobs WHERE kind=ANY($1) AND ((payload::jsonb->>'deployment_id')::bigint=ANY($2) OR (payload::jsonb->'fact'->>'deployment_id')::bigint=ANY($2))",
        &[&vec!["deployable-lifecycle","deployable-terminal"],&deployments]).await.unwrap().iter().map(|r|r.get("job_id")).collect();
    db.execute("DELETE FROM game.jobs WHERE job_id=ANY($1)",&[&jobs]).await.unwrap();
    db.execute("DELETE FROM game.deployable_terminal_receipts WHERE deployment_id=ANY($1)",&[&deployments]).await.unwrap();
    db.execute("DELETE FROM game.space_item_state WHERE deployment_id=ANY($1)",&[&deployments]).await.unwrap();
    f.cleanup().await;
    assert!(db.query("SELECT 1 FROM game.space_item_state WHERE deployment_id=ANY($1)",&[&deployments]).await.unwrap().is_empty());
    assert!(db.query("SELECT 1 FROM game.deployable_terminal_receipts WHERE deployment_id=ANY($1)",&[&deployments]).await.unwrap().is_empty());
    assert!(db.query("SELECT 1 FROM game.jobs WHERE job_id=ANY($1)",&[&jobs]).await.unwrap().is_empty());
}
