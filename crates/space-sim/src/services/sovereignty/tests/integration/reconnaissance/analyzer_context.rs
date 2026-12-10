//! Bounded read-only observations around real analyzer Activate calls.
//! Never prepares, refreshes or mutates the resident fit or consumes notifications.
use super::super::fixture::Fixture;
use crate::client::Client;
use infinity_dogma::Key;

pub(super) async fn observe(f:&Fixture,client:&mut Client,module:i64,hub:i64,stage:&str,sequence:u64,point:&str) {
    let character=client.session.int("charid");
    let ship=client.session.int("shipid");
    let system=client.session.int("solarsystemid2");
    eprintln!("recon analyzer context sequence={sequence} stage={stage} point={point} sid={} userid={:?} character={character:?} corporation={:?} alliance={:?} station={:?} solarsystemid={:?} solarsystemid2={system:?} ship={ship:?} module={module} hub={hub}; sequential observations, not atomic with Activate",
        client.session.sid,client.session.int("userid"),client.session.int("corpid"),client.session.int("allianceid"),client.session.int("stationid"),client.session.int("solarsystemid"));
    // The Client exposes queued production packets, not its private receiver.
    // Inspect without draining or rebuilding any notification or transport state.
    let mut notifications=0;
    for packet in &client.outbox {
        if packet.command!=infinity_wire::macho::cmd::NOTIFICATION {continue;}
        if notifications<16 {
            eprintln!("recon analyzer actual queued notification sequence={sequence} point={point} destination={:?} body={:?}",packet.destination,packet.body);
        }
        notifications+=1;
    }
    eprintln!("recon analyzer sequence={sequence} point={point} actual_queued_notification_count={notifications} printed_limit=16; private_Client_receiver=unknown (no public read-only accessor); prepare_core_expiry_result=unknown (not invoked)");
    let Some(system)=system else {
        eprintln!("recon analyzer sequence={sequence} point={point} actor=unknown (Client has no system)");
        return;
    };
    let observed=f.resources.world.with(system,move |actor| {
        // Every method below borrows &System. In particular resident_fit does
        // not enter with_combat_fit/prepare_core or rebase expired inputs.
        let ball=|id|actor.ball(id).map(|ball|(ball.id,ball.type_id,ball.owner_id,ball.mode,ball.radius,ball.pos,ball.vel));
        let resident=ship.and_then(|ship|actor.resident_fit(ship,move |fit,membership|
            (membership,fit.dogma.source_type(Key::Ship),fit.dogma.source_type(Key::Module(module)),fit.dogma.module_state(module))));
        format!("actor_present=true actor_now_ms={} ship_ball={:?} ship_sample={:?} hub_ball={:?} hub_sample={:?} pilot_ball_id={:?} persistent_membership={:?} combat_membership={:?} combat_phase={:?} resident_fit_membership_ship_type_module_type_online_active={resident:?}",
            actor.now_ms(),ship.and_then(ball),ship.and_then(|ship|actor.sample_position(ship)),ball(hub),actor.sample_position(hub),
            character.and_then(|character|actor.pilot_ball(character).map(|ball|ball.id)),
            ship.and_then(|ship|actor.persistent_generation(ship)),ship.and_then(|ship|actor.combat_membership_generation(ship)),
            ship.and_then(|ship|actor.combat_phase(ship)))
    });
    match tokio::time::timeout(std::time::Duration::from_secs(3),observed).await {
        Ok(Some(snapshot))=>eprintln!("recon analyzer actor sequence={sequence} stage={stage} point={point} {snapshot}"),
        Ok(None)=>eprintln!("recon analyzer actor sequence={sequence} stage={stage} point={point} actor_present=false; resident fields=unknown"),
        Err(_)=>eprintln!("recon analyzer actor sequence={sequence} stage={stage} point={point} unknown: bounded 3s read expired; original Activate result remains authoritative"),
    }
}
