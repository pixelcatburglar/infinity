//! Independent soul-bound consumers of inventory, economy and industry dispatch.
//! Mirrors soulBound/client and inventory controllers against real game rows and
//! startup SDE rules; no transport host or graphical-client behavior is simulated.
use crate::{client::Client, db::Db};
use infinity_core::consts::{FLAG_HANGAR, ROLE_GML};
use infinity_service::call::{Call, CallError, CallResult};
use infinity_storage::dao::items::transfers;
use marshal::Value;
use super::fixture;

mod authorization;
mod inventory;
#[cfg(feature = "tests-effects")]
mod industry;
mod capture;
mod custody;

struct Station {
    db: Db,
    client: Client,
    _peer: tokio::net::TcpStream,
    actor: fixture::Fixture,
    station: i64,
}
impl Station {
    async fn new() -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let actor = fixture::create(&db).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let station = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()
            && infinity_economy::industry::Facility::from_station(&sde,s).is_some_and(|facility| facility.activities().contains(&infinity_sde::industry::MANUFACTURING))).unwrap().station_id;
        let ship = infinity_storage::dao::items::creation::rookie_ship(&db, infinity_core::consts::TYPE_CAPSULE, actor.character, station, FLAG_HANGAR).await.unwrap();
        infinity_storage::dao::items::ship_assembly::begin_new(&db, &[ship]).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=$2,ship_id=$3,balance=1000000000 WHERE character_id=$1", &[&actor.character, &station, &ship]).await.unwrap();
        let (mut client, peer) = super::client(db.clone(), actor.character).await;
        let row = sde.map.station(station).unwrap();
        client.session.apply(vec![("stationid", Value::Int(station)), ("shipid", Value::Int(ship)), ("solarsystemid2", Value::Int(row.solar_system_id.unwrap())), ("regionid", Value::Int(row.region_id.unwrap()))]);
        client.login.role = ROLE_GML;
        client.login.user_id = actor.account;
        Self { db, client, _peer: peer, actor, station }
    }
    async fn stack(&self, kind: i32, quantity: i64) -> i64 {
        transfers::insert(&self.db, kind, self.actor.character, self.station, FLAG_HANGAR, quantity).await.unwrap()
    }
    fn hangar(&self) -> Value {
        Value::tuple([Value::Int(self.station), Value::Int(crate::services::inventory::CONTAINER_HANGAR), Value::Int(self.actor.character)])
    }
    async fn cleanup(self) {
        self.client.world.unobserve(self.actor.character);
        self.db.execute("DELETE FROM game.jobs WHERE job_id IN (SELECT 'industry.ready:' || job_id::text FROM game.industry_jobs WHERE installer_id=$1)", &[&self.actor.character]).await.unwrap();
        self.db.execute("DELETE FROM game.industry_jobs WHERE installer_id=$1", &[&self.actor.character]).await.unwrap();
        self.db.execute("DELETE FROM game.crate_rewards WHERE character_id=$1", &[&self.actor.character]).await.unwrap();
        self.db.execute("DELETE FROM game.crate_openings WHERE character_id=$1", &[&self.actor.character]).await.unwrap();
        fixture::cleanup(&self.db, self.actor).await.unwrap();
    }
}
async fn rpc(c: &mut Client, service: &str, method: &str, args: &[Value], kwargs: &Value, bind: Option<&Value>) -> CallResult {
    static NEXT_CALL_ID: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    let request = Some(infinity_service::call::RequestKey {
        session_id: c.session.sid,
        call_id: NEXT_CALL_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
    });
    crate::services::dispatch(c, &Call { request, service, method, args, kwargs, bound: bind.is_some(), bind_params: bind }).await
}
async fn bind(c: &mut Client, item: i64) {
    let location: i64 = c.db.query_one("SELECT location_id FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().get("location_id");
    let params = Value::tuple([Value::Int(location)]);
    assert_eq!(rpc(c, "invInventory", "QABound", &[Value::Int(item)], &Value::Dict(vec![]), Some(&params)).await.unwrap(), Value::None);
}
fn refused(result: CallResult) {
    assert!(matches!(result, Err(CallError::User { .. })), "expected gameplay refusal: {result:?}");
}
async fn quantity(db: &Db, item: i64) -> i64 {
    db.query_opt("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().map_or(0, |row| row.get("quantity"))
}
async fn binding(db: &Db, item: i64) -> Option<i64> {
    db.query_opt("SELECT bound_owner_id FROM game.item_soul_bindings WHERE item_id=$1", &[&item]).await.unwrap().map(|row| row.get("bound_owner_id"))
}
fn bound_value(item: i64, owner: i64, bound: i64) -> Value {
    infinity_service::values::keyval([("itemID", Value::Int(item)), ("bound", Value::Int(bound)), ("ownerID", Value::Int(owner))])
}
