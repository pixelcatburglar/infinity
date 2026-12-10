//! Persisted command nodes through the native ballpark, warp and Entosis consumers.
//! The dedicated fixture owns the real content host and items. Calendar advance
//! and recovery prepare persisted nodes; navigation, locks, paid Hub/node cycles
//! and endpoint settlement use production paths at unmodified wall-clock speed.
use super::{fixture::Fixture, native};
use std::time::Duration;
use marshal::Value;
use infinity_wire::{conn::Conn, macho::{Address, Packet}};
use crate::services::{combat::{Ctx, targeting_charges}, effects::registry::{self, EffectAttribute}};
use infinity_core::consts::dogma::EFFECT_ENTOSIS_LINK;

pub(super) async fn run(f: &Fixture) {
    let campaign = reinforce_native(f).await;
    let r = &f.resources;
    let ids = f.ids;
    let node = infinity_storage::dao::sovereignty::nodes::list(&r.db, Some(campaign.campaign_id), None)
        .await.unwrap().into_iter().next().expect("persisted campaign node");
    let system = node.system_id;
    let target = node.item_id;
    let distant = [node.x + 1.0e8, node.y, node.z];
    f.install_pilot_in_system(0, system, distant).await;
    let (mut client, peer) = native::client(f, 0, system).await;
    let peer_address = peer.peer_addr().unwrap();
    let mut peer = Conn::new(peer, peer_address);
    r.world.register_pilot(ids.characters[0], client.notify_tx.clone());
    client.reset_destiny();
    r.world.observe(system, ids.characters[0], ids.ships[0], client.destiny_tx.clone()).await.unwrap();
    let expected_source = crate::services::sovereignty::wire::campaign_source(&campaign);
    let receive = async {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let packet = Packet::from_value(&peer.recv().await.unwrap().expect("native scene packet")).unwrap();
                let Address::Broadcast { broadcast_id, .. } = &packet.destination else { continue };
                if broadcast_id.as_text().as_deref() != Some("DoDestinyUpdate") { continue; }
                let envelope = packet.body[0].items().unwrap();
                let payload = marshal::loads(envelope[1].as_bytes().unwrap()).unwrap();
                if let Some(slim) = native::node_slim(&payload, target) {
                    let Value::Instance(_, fields) = slim else { unreachable!() };
                    assert_eq!(fields.get("campaign_sourceInfo"), Some(&expected_source));
                    assert!(fields.get("entosis_score").and_then(Value::items).is_some());
                    return;
                }
            }
        }).await.expect("native node scene deadline");
    };
    let (sent, ()) = tokio::join!(client.flush_destiny_actions(system), receive);
    sent.unwrap();
    assert!(r.world.with(system, move |actor| {
        let ball = actor.ball(target).unwrap();
        ball.global && !ball.free && actor.visible_to(ids.characters[0], target)
            && !actor.same_bubble(ids.ships[0], target)
    }).await.unwrap());
    let bind = Value::Int(system);
    let kwargs = Value::dict([("minRange", Value::Float(5000.0))]);
    native::call(&mut client, "beyonce", "CmdWarpToStuff", &[Value::str("item"), Value::Int(target)], true, Some(&bind), &kwargs).await.unwrap();
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let arrived = r.world.with(system, move |actor| {
                actor.sampled_ball(ids.ships[0]).zip(actor.sampled_ball(target)).is_some_and(|(ship, target)|
                    ship.mode != crate::space::MODE_WARP && crate::space::dist(ship.pos, target.pos)
                        - f64::from(ship.radius) - f64::from(target.radius) < 10_000.0)
            }).await.unwrap();
            if arrived { break; }
            assert!(r.world.after(system, 100).await);
        }
    }).await.expect("native command-node warp arrival");
    lock_target(f, 0, system, target).await;
    let anchor = infinity_storage::dao::sovereignty::capture::read(&r.db, target).await.unwrap().unwrap();
    let capture_seconds = anchor.capture_time_seconds * campaign.adm;
    let duration = begin_paid_capture(f, 0, system, target, &mut client, capture_seconds,
        anchor.defensive_regen_rate / campaign.adm, distant).await;
    // This is a real default-duration capture, not a fabricated endpoint DTO.
    // Allow the final paid-cycle publication and the guarded durable worker.
    let endpoint_timeout = Duration::from_secs_f64(
        infinity_core::time::ms_to_seconds(duration) + capture_seconds,
    ).saturating_add(Duration::from_secs(120));
    tokio::time::timeout(endpoint_timeout, async {
        while infinity_storage::dao::sovereignty::nodes::read(&r.db, target).await.unwrap().is_some() {
            assert!(r.world.after(system, 1000).await);
        }
    }).await.expect("actual paid node endpoint must settle through the capture worker");
    let settled = infinity_storage::dao::sovereignty::campaigns::read(&r.db, campaign.campaign_id)
        .await.unwrap().unwrap();
    let policy = crate::lua::retained_content(&campaign.content_namespace, &campaign.content_version)
        .unwrap();
    assert_eq!(settled.defender_score, campaign.defender_score + policy.campaign().unwrap().score_per_node);
    assert!(r.world.with(system, move |actor| actor.ball(target).is_none()).await.unwrap());
    targeting_charges::clear_locks_on(&r.world, system, ids.ships[0], ids.characters[0]);
    tokio::time::timeout(Duration::from_secs(30), async {
        while r.world.with(system, move |actor| crate::space::sovereignty::links::blocks(actor, ids.ships[0])).await.unwrap() {
            assert!(r.world.after(system, 100).await);
        }
    }).await.expect("settled node retires the original paid link");
    client.leave_world().await.unwrap();
}

pub(super) async fn lock_target(f: &Fixture, pilot: usize, system: i64, target: i64) {
    let r = &f.resources;
    let ids = f.ids;
    let (notifications, _received) = tokio::sync::mpsc::unbounded_channel();
    let identity = f.identity(pilot);
    let cx = Ctx::from_identity(&identity, &r.db, &r.world, Some(system), notifications).unwrap();
    targeting_charges::add_target_ctx(&cx, target, true).await.unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        while !targeting_charges::targets_of(ids.characters[pilot]).contains(&target) {
            assert!(r.world.after(system, 100).await);
        }
    }).await.expect("native sovereignty target lock");
}

/// Native module activation and renewal, shared by the owned Hub and node.
pub(super) async fn begin_paid_capture(f: &Fixture, pilot: usize, system: i64, target: i64,
    client: &mut crate::client::Client, capture_seconds: f64, expected_rate: f64, distant: [f64; 3]) -> f64 {
    let r = &f.resources;
    let ids = f.ids;
    let identity = f.identity(pilot);
    let effect = registry::resolve(&r.sde, EFFECT_ENTOSIS_LINK).unwrap();
    let effect_name = r.sde.dogma.effect(EFFECT_ENTOSIS_LINK).unwrap().name.as_ref().unwrap();
    let fit = crate::services::fit::Fit::load_in_space(&r.db, &r.world, system, ids.characters[pilot], ids.ships[pilot]).await.unwrap();
    let duration = fit.dogma.value(infinity_dogma::Key::Module(ids.modules[pilot]), effect.attribute(EffectAttribute::Duration).unwrap());
    assert!(duration.is_finite() && duration > 0.0);
    let units = fit.dogma.value(infinity_dogma::Key::Module(ids.modules[pilot]),
        infinity_core::consts::dogma::ATTR_CONSUMPTION_QUANTITY).ceil() as i64;
    let (repeat, required) = super::fixture::paid_capture_budget(capture_seconds, duration, units);
    let fuel = infinity_storage::dao::items::loading::load_items(&r.db,
        infinity_storage::dao::items::loading::ItemQuery::Id(ids.fuel[pilot])).await.unwrap().remove(0);
    eprintln!("recon paid fuel target={target} pilot={pilot} module={} fuel_item={} fuel_type={} persisted_available={} required={required} repeat={repeat} units={units} duration_ms={duration} capture_seconds={capture_seconds}; persisted quantity excludes actor pending consumption",
        ids.modules[pilot],ids.fuel[pilot],fuel.type_id,fuel.quantity);
    assert!(units > 0 && fuel.quantity >= required,
        "the real fixture must provision every paid warmup/capture cycle: available={}, required={}", fuel.quantity, required);
    let admitted = r.world.with(system, move |actor|
        crate::space::sovereignty::links::admission(actor, ids.characters[pilot], ids.ships[pilot], target))
        .await.unwrap();
    assert!(admitted.is_some(), "the real pilot, live combat membership and published target/window must admit Entosis before Activate");
    let dogma_bind = Value::tuple([Value::Int(system), Value::Int(infinity_core::consts::GROUP_SOLAR_SYSTEM)]);
    native::call(client, "dogmaIM", "Activate", &[Value::Int(ids.modules[pilot]), Value::str(effect_name), Value::Int(target), Value::Int(repeat)], true, Some(&dogma_bind), &Value::Dict(vec![])).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while !r.world.with(system, move |actor| crate::space::sovereignty::links::blocks(actor, ids.ships[pilot])).await.unwrap() {
            assert!(r.world.after(system, 100).await);
        }
    }).await.expect("native paid sovereignty warmup");
    let rate = r.world.with(system, move |actor| actor.ball(target).unwrap().slim.iter()
        .find(|(key, _)| *key == "entosis_score").unwrap().1.items().unwrap()[2].items().unwrap()[2].as_float().unwrap()).await.unwrap();
    assert!((rate - expected_rate).abs() < 1e-9, "paid first cycle warms up without active capture speed");
    assert!(crate::services::ship::warp_to(&identity, &r.db, &r.world, Some(system),
        crate::space::system::warp::WarpDestination::Ordinary { point: distant, object_radius: None, min_range: 0.0 }, None)
        .await.is_err(), "the existing Entosis movement gate also protects command nodes");
    let activation = crate::services::combat::state().active.get(&ids.modules[pilot]).unwrap().stop.clone();
    let first_activation = activation.clone();
    let warmup = r.world.with(system, move |actor|
        crate::space::sovereignty::links::cycle(actor, ids.modules[pilot], &first_activation))
        .await.unwrap().expect("actual paid first-cycle proof");
    assert!(!warmup.scoring);
    let scoring_timeout = Duration::from_secs_f64(infinity_core::time::ms_to_seconds(duration))
        .saturating_add(Duration::from_secs(30));
    let scoring = tokio::time::timeout(scoring_timeout, async {
        loop {
            let token = activation.clone();
            let proof = r.world.with(system, move |actor|
                crate::space::sovereignty::links::cycle(actor, ids.modules[pilot], &token))
                .await.unwrap().expect("original activation must survive warmup");
            if proof.scoring { break proof; }
            assert!(r.world.after(system, 100).await);
        }
    }).await.expect("real paid renewal must publish an active scoring interval");
    assert_eq!(scoring.contributor, warmup.contributor);
    assert_eq!(scoring.membership_generation, warmup.membership_generation);
    assert!(scoring.expires_sim > warmup.expires_sim);
    duration
}

/// Bootstrap only the preceding neutral claim; the enemy endpoint below is
/// generated by real paid intervals and settled by the production actor worker.
async fn reinforce_native(f: &Fixture) -> infinity_storage::dao::sovereignty::campaigns::CampaignRow {
    use infinity_storage::dao::sovereignty::{campaigns, capture, nodes, structures, systems, windows};
    use crate::services::sovereignty::{self, deploy::{self, DeployRequest}};
    let r = &f.resources;
    let ids = f.ids;
    let system = ids.systems[0];
    let hub = deploy::deploy(r.clone(), f.identity(0), DeployRequest {
        source_item_id: ids.sources[0], quantity: 1, whose_behalf: None,
    }).await.unwrap().item_id;
    super::scenarios::claim_for(f, hub, 0).await;
    let before = systems::read(&r.db, system).await.unwrap().unwrap();
    let now = infinity_core::time::filetime_now();
    let window = windows::read(&r.db, system, before.ownership_epoch, now).await.unwrap()
        .into_iter().find(|window| window.state != 2 && window.starts_at <= now && now < window.ends_at)
        .expect("run this real-time exact inside the production initial-claim vulnerability window");
    assert!(r.world.with(system, move |actor|
        crate::space::sovereignty::links::window_allows(actor, ids.alliances[1]))
        .await.unwrap(), "the initial claim window must reach the actor after its new Hub ownership epoch");
    let position = r.world.with(system, move |actor| {
        let source = actor.sampled_ball(ids.ships[2]).unwrap();
        let hub = actor.sampled_ball(hub).unwrap();
        [hub.pos[0], hub.pos[1], hub.pos[2] + f64::from(source.radius) + f64::from(hub.radius) + 100.0]
    }).await.unwrap();
    f.install_pilot_in_system(2, system, position).await;
    let (mut client, _peer) = native::client(f, 2, system).await;
    r.world.register_pilot(ids.characters[2], client.notify_tx.clone());
    lock_target(f, 2, system, hub).await;
    let anchor = capture::read(&r.db, hub).await.unwrap().unwrap();
    assert_eq!((anchor.controlling_team, anchor.score), (Some(ids.alliances[0]), 1.0));
    // Owned Hubs retain their existing unit active rate: clear the defender's
    // full score, then build the aggregate attacker's full score.
    let capture_seconds = anchor.capture_time_seconds * 2.0;
    let distant = [position[0] + 1.0e8, position[1], position[2]];
    let duration = begin_paid_capture(f, 2, system, hub, &mut client, capture_seconds, 0.0, distant).await;
    let endpoint_timeout = Duration::from_secs_f64(capture_seconds + infinity_core::time::ms_to_seconds(duration))
        .saturating_add(Duration::from_secs(120));
    let reinforced = tokio::time::timeout(endpoint_timeout, async {
        loop {
            if let Some(row) = campaigns::for_hub(&r.db, hub).await.unwrap() { break row; }
            assert!(r.world.after(system, 1000).await);
        }
    }).await.expect("actual owned Hub endpoint must reinforce through the actor worker");
    assert_eq!(reinforced.state, 0);
    assert_eq!(reinforced.adm, window.adm);
    assert_eq!(systems::read(&r.db, system).await.unwrap().unwrap(), before);
    assert!(structures::read(&r.db, hub).await.unwrap().is_some());
    assert!(nodes::list(&r.db, Some(reinforced.campaign_id), None).await.unwrap().is_empty());
    client.leave_world().await.unwrap();
    // Only the low-frequency calendar kernel receives a captured future time.
    // Recovery rebases the newly persisted nodes to the actual online clock;
    // all subsequent paid intervals run at unmodified wall-clock speed.
    sovereignty::campaigns::advance(r, reinforced.campaign_id, reinforced.starts_at).await.unwrap();
    assert_eq!(nodes::list(&r.db, Some(reinforced.campaign_id), None).await.unwrap().len(), 4);
    sovereignty::recovery::recover(r).await.unwrap();
    crate::space::sovereignty::open(&r.world);
    campaigns::read(&r.db, reinforced.campaign_id).await.unwrap().unwrap()
}
