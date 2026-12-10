//! Shared persisted hull admission and real stargate trips for player-flow tests.
use crate::{db::Db, space};

pub(crate) async fn admit_fixture_ship(db: &Db, world: &std::sync::Arc<space::World>,
    system: i64, character: i64, hull: i64, piloted: bool) {
    world.system(system).await.unwrap();
    let item = infinity_storage::dao::items::loading::load_items(db,
        infinity_storage::dao::items::loading::ItemQuery::Id(hull)).await.unwrap()
        .into_iter().next().expect("persisted fixture hull");
    let row = infinity_storage::dao::items::space_ships::FreeShip {
        item_id: hull, type_id: item.type_id, owner_id: character, corporation_id: 1,
        alliance_id: -1, pos: [0.0; 3],
    };
    let mut prepared = if piloted {
        crate::services::ship::balls::piloted(db, world.sde().clone(), &row, character, 0.0).await.ok().unwrap()
    } else {
        crate::services::ship::balls::unpiloted(db, world.sde().clone(), &row).await.ok().unwrap()
    };
    prepared.ball.radius = 50.0;
    world.remove_ball(system, hull).await;
    world.with(system, move |s| prepared.install(s, |s, ball| {
        if piloted { s.add_ship(ball); } else { s.add_persistent_ship(ball); }
    })).await.unwrap();
}

pub(crate) fn gate_pair(sde: &infinity_sde::Sde) -> (i64, i64, i64, i64) {
    let has_geometry = |id| sde.map.celestial(id)
        .is_some_and(|c| c.x.is_some() && c.y.is_some() && c.z.is_some());
    sde.map.all_celestials().find_map(|celestial| {
        let gate = sde.map.stargate(celestial.item_id)?;
        let (to, origin, destination) = (gate.dest_stargate_id?, gate.solar_system_id?, gate.dest_solar_system_id?);
        let ancestry = |system| sde.map.system(system)
            .is_some_and(|s| s.constellation_id.is_some() && s.region_id.is_some());
        (origin != destination && has_geometry(celestial.item_id) && has_geometry(to) && ancestry(origin) && ancestry(destination))
            .then_some((celestial.item_id, to, origin, destination))
    }).expect("SDE stargate pair with coordinates and ancestry")
}

/// Produce journal facts without starting consumers or acknowledging their receipts.
#[cfg(feature = "tests-gateway")]
pub(crate) async fn achievement_gate_trip(db: &Db, world: &std::sync::Arc<space::World>,
    config: std::sync::Arc<infinity_config::Config>, owner: super::Fixture, jumps: usize) -> (i64, i64) {
    use marshal::Value;
    use crate::services::ship::transition_fixture::{approach_station, APPROACH_CLEARANCE};
    let (from, to, origin, destination) = gate_pair(world.sde());
    let ship = infinity_storage::dao::items::creation::positioned(db,
        infinity_core::consts::TYPE_CAPSULE, owner.character, origin, [0.0; 3]).await.unwrap();
    let location = world.sde().map.system(origin).unwrap();
    db.execute("UPDATE game.characters SET ship_id=$2, station_id=NULL, solar_system_id=$3, constellation_id=$4, region_id=$5 WHERE character_id=$1",
        &[&owner.character, &ship, &origin, &location.constellation_id, &location.region_id]).await.unwrap();
    admit_fixture_ship(db, world, origin, owner.character, ship, true).await;
    let login = crate::handshake::Login { user_id: owner.account, user_name: owner.account.to_string(), role: 0,
        client_id: owner.character, session_id: owner.character, language_id: "EN".into() };
    let (_listener, _peer, mut client) = crate::services::tests::connected_client(db.clone(), world.sde().clone(), world.clone(), config, login).await;
    client.session.apply(vec![("userid", Value::Int(owner.account)), ("charid", Value::Int(owner.character)),
        ("corpid", Value::Int(1)), ("shipid", Value::Int(ship)), ("solarsystemid", Value::Int(origin)),
        ("solarsystemid2", Value::Int(origin)), ("constellationid", Value::Int(location.constellation_id.unwrap())),
        ("regionid", Value::Int(location.region_id.unwrap()))]);
    let online = infinity_core::session::OnlineSession::from_session(&client.session).unwrap();
    crate::services::presence::online(&infinity_service::identity::Identity::from_session(&client.session), world,
        &client.chat, client.notify_tx.clone(), None, online);
    let mut system = origin;
    for index in 0..jumps {
        let (departure, arrival, next) = if index % 2 == 0 { (from, to, destination) } else { (to, from, origin) };
        approach_station(world, system, departure, ship, APPROACH_CLEARANCE).await;
        let args = [Value::Int(departure), Value::Int(arrival), Value::Int(ship)];
        let kwargs = Value::None;
        crate::services::dispatch(&mut client, &infinity_service::call::Call { request: None, service: "beyonce", method: "CmdStargateJump",
            args: &args, kwargs: &kwargs, bound: true, bind_params: None }).await.unwrap();
        system = next;
    }
    (ship, system)
}
