//! Alpha player flows through the root service dispatcher and cold Fit loader.
//! Mirrors skillsvc.py, skillQueueSvc.py, clone_grade_svc.py and dogma brain updates.
//! Uses isolated account/character/item rows plus immutable startup SDE; captures
//! retain real root replies and production notification marshal bytes, not TCP.
use super::{fixture, journal};
use crate::{client::Client, db::Db, services::fit::Fit};
use infinity_core::{consts::{CATEGORY_SKILL, FLAG_HANGAR, GM_ROLES}, time::filetime_now};
use infinity_service::{call::{Call, CallError, CallResult}, subscriptions::{ALPHA, OMEGA}};
use infinity_social::skills::{formulas::sp_for_level, training::skill_type};
use infinity_storage::dao::skills::training as learned;
use marshal::Value;
use serde_json::{json, Value as Json};

mod assets;
mod protocol;

struct Scene {
    client: Client,
    _peer: tokio::net::TcpStream,
    fixture: fixture::Fixture,
    station: i64,
}
impl Scene {
    async fn new() -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let f = fixture::create(&db).await.unwrap();
        let (mut client, peer) = super::client(db.clone(), f.character).await;
        client.login.user_id = f.account;
        client.login.session_id = f.account;
        let station = client.sde.map.stations().find(|s| s.solar_system_id.is_some()).unwrap();
        let (station, system) = (station.station_id, station.solar_system_id.unwrap());
        let location = client.sde.map.system(system).unwrap();
        infinity_storage::dao::characters::ship::location(&db, f.character, system,
            location.constellation_id.unwrap(), location.region_id.unwrap()).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&f.character, &station]).await.unwrap();
        client.session.apply(vec![("userid", Value::Int(f.account)), ("stationid", Value::Int(station)),
            ("solarsystemid2", Value::Int(system)), ("corpid", Value::Int(1))]);
        Self { client, _peer: peer, fixture: f, station }
    }
    async fn grade(&self, grade: i16) {
        // The existing authorized administrative path, never direct grade-row edits.
        crate::services::subscriptions::management::set(&self.client.db, &self.client.world,
            self.fixture.account, GM_ROLES, self.fixture.account, grade, None, 0).await.unwrap();
    }
    async fn train(&self, skill: i32, level: i32) {
        let points = sp_for_level(skill_type(&self.client.sde, skill).rank, i64::from(level));
        learned::starting_skill(&self.client.db, self.fixture.character, skill, level, points).await.unwrap();
    }
    async fn call(&mut self, service: &str, method: &str, args: &[Value]) -> CallResult {
        let kwargs = Value::Dict(vec![]);
        crate::services::dispatch(&mut self.client, &Call { request: None, service, method, args,
            kwargs: &kwargs, bound: matches!(service, "skillHandler" | "ship"), bind_params: None }).await
    }
    async fn close(self) {
        self.client.world.unregister_pilot_generation(self.fixture.character, None);
        self.client.db.execute("UPDATE game.characters SET ship_id=NULL WHERE character_id=$1", &[&self.fixture.character]).await.unwrap();
        self.client.db.execute("DELETE FROM game.skill_history WHERE character_id=$1", &[&self.fixture.character]).await.unwrap();
        self.client.db.execute("DELETE FROM game.character_expert_systems WHERE character_id=$1", &[&self.fixture.character]).await.unwrap();
        fixture::cleanup(&self.client.db, self.fixture).await.unwrap();
    }
}

fn skill_entry(value: &Value, id: i32) -> (i32, i64, Option<i32>) {
    let Value::Dict(entries) = value else { panic!("skill dictionary") };
    let entry = &entries.iter().find(|(k, _)| k.as_int() == Some(i64::from(id))).unwrap().1;
    let Value::Reduce { data, .. } = entry else { panic!("CharacterSkillEntry reduce") };
    let parts = data.items().unwrap();
    assert_eq!(parts[0], Value::global("characterskills.common.character_skill_entry.CharacterSkillEntry"));
    let args = parts[1].items().unwrap();
    (args[1].as_int().unwrap() as i32, args[2].as_int().unwrap(), args[4].as_int().map(|v| v as i32))
}

fn queue(skill: i32, level: i32) -> Value {
    Value::Dict(vec![(Value::Int(0), Value::tuple([Value::Int(i64::from(skill)), Value::Int(i64::from(level))]))])
}
fn error(result: CallResult, name: &str) {
    assert!(matches!(result, Err(CallError::User { msg, .. }) if msg == name), "expected {name}");
}
fn skill_oracle(id: i32, level: i32, points: i64, rank: f64) -> Json {
    json!({"type":"skill-dict", "entries":[{"id":id,"level":level,"points":points,"rank":rank,"virtual":null}]})
}
fn plan(records: &mut Vec<Json>, id: &str, character: i64, service: &str, method: &str, args: Json, expected: Json) {
    journal::plan_call(records, id, character, service, method, args, expected);
}
