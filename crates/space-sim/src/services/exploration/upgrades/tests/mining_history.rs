//! A lawful initial *history*, not a shortened freshly generated asteroid field.
//! A prior real source-ordinal draw selected the retained Large auxiliary layout;
//! its previous rocks have already been mined and one actual ore unit remains.
//! No running field is edited, no production timer/probability is overridden,
//! and this scenario does not claim to wait 24 hours or mine a complete deposit.
use super::*;
use crate::lua::content::sov_upgrades::Definitions;
use crate::services::{effects::{EffectKind, registry::{self, EffectAttribute}}, fit::Fit};
use crate::services::tests::fixture::combat;
use crate::space::asteroids::{self, GenerationInputs};
use infinity_core::consts::{FLAG_HANGAR, dogma::ATTR_MAX_RANGE};
use infinity_dogma::Key;

#[derive(Clone)]
pub(super) struct History {
    site: i64, system: i64, position: V3, rock: i64, ore: i32,
    prior_item: i64, hub: i64, epoch: i64, due_at: i64,
}

pub(super) async fn equip(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, owner: i64,
    ship: i64, old_module: i64) -> Result<(i64, i32), CallError> {
    let miner = combat::named(sde, "Miner I");
    let module = combat::equip_type(ex, sde, owner, ship, Some(old_module), miner, &[]).await?;
    Ok((module, miner))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn initial(ex: &(impl Executor + ?Sized), sde: &Arc<Sde>, definitions: &Arc<Definitions>,
    source: i64, clock: &Clock, effect: &UpgradeEffect, owner: i64, station: i64, now: i64) -> Result<History, CallError> {
    let UpgradeEffect::Site { selection, .. } = effect else { panic!("mining effect") };
    let escalation = selection.escalation.as_ref().expect("published mineral Large auxiliary policy");
    let (prior, age) = prior(clock, effect).expect("a lawful prior source draw inside the unchanged auxiliary lifetime");
    let (_, normal) = spawning::select(sde, definitions, source, effect, None, &mut spawning::Draw::new(&prior, "layout"))?;
    let mut site = spawning::prepare(ex, sde, definitions, source, &prior, effect, Some(normal)).await?;
    let layout = dungeons::definition(&site)?;
    assert_eq!(layout.completion, crate::lua::content::exploration_dungeons::Completion::Resources);
    let object = layout.rooms.iter().flat_map(|room| &room.objects).find(|object|
        object.role == crate::lua::content::exploration_dungeons::ObjectRole::Resource).expect("Large layout resource");
    let distribution = object.distribution.as_ref().expect("retained mineral resource selection");
    let info = system_info(sde, site.system)?;
    let selected = distribution.selections.iter().find(|selected|
        (selected.security[0]..=selected.security[1]).contains(&info.security)
            && (selected.classes.is_empty() || selected.classes.contains(&info.class))
            && (selected.difficulty[0]..=selected.difficulty[1]).contains(&site.difficulty)).expect("legal retained ore selection");
    let ore = *selected.candidates.first().expect("compiled mineral type");
    let radius = distribution.radius_limits[0] as f32;
    let mut position = std::array::from_fn(|axis| site.pos[axis] + object.offset[axis]);
    position[0] += distribution.distance[0];
    // Concrete already-mined history: the initial remainder is not a fresh full
    // layout roll. One previously collected unit is still owned in a station,
    // independently of the last unit this scenario will actually extract.
    let prior_item = items::transfers::insert(ex, ore, owner, station, FLAG_HANGAR, 1).await.map_err(db_err)?;
    let inputs = GenerationInputs::authored(site.pos, [(ore, 1, radius, position)]);
    let resources = asteroids::prepare_field(ex, site.system, site.id, now - filetime_ticks_from_seconds(age), &inputs, false).await?;
    let ids = resources.ids();
    assert_eq!(ids.len(), 1);
    site.containers = Some(ids.clone());
    site.in_space = true;
    save_site(ex, &site).await?;
    let due_at = now - filetime_ticks_from_seconds(age) + filetime_ticks_from_seconds(escalation.lifetime_seconds);
    site_deadline(ex, clock.hub, clock.type_id, clock.epoch, site.id, due_at, false).await?;
    assert!(dao::by_site(ex, site.id).await.map_err(db_err)?.is_none(), "auxiliary has no ordinary slot binding");
    Ok(History { site: site.id, system: site.system, position: site.pos, rock: ids[0], ore,
        prior_item, hub: clock.hub, epoch: clock.epoch, due_at })
}

/// Restore the explicit initial saved history through the production cold scene
/// and asteroid projection paths before the parent's first scheduler operation.
pub(super) async fn publish(db: &Db, world: &Arc<World>, history: &History) -> Result<(), CallError> {
    let site = infinity_storage::dao::exploration::sites(db, history.system).await.map_err(db_err)?
        .into_iter().find(|site| site.id == history.site).map(site_from_row).expect("committed historical site");
    state().sites.insert(site.id, site);
    let cold = dungeons::cold::prepare(db, world.sde(), history.system).await?;
    world.with(history.system, move |actor| cold.install(actor)).await.expect("historical actor");
    let inputs = Arc::new(GenerationInputs::authored(history.position, []));
    let (system, site) = (history.system, history.site);
    let resources = db.transaction(|ex, _: &mut Outbox<()>| {
        let inputs = inputs.clone();
        Box::pin(async move { asteroids::prepare_field(ex, system, site, filetime_now(), &inputs, false).await })
    }, |resources, _: Outbox<()>| async move { Ok(resources) }).await?;
    let ids = resources.ids();
    assert_eq!(ids, vec![history.rock]);
    let actor = world.asteroid_actor(history.system).expect("initial asteroid actor");
    assert!(asteroids::publish(world, history.system, &actor, resources).await);
    track_site_clearance(db.clone(), world.clone(), history.site, history.system, ids, None);
    Ok(())
}

pub(super) async fn exercise(client: &mut Client, module: (i64, i32), history: History) {
    assert_eq!(client.session.int("solarsystemid"), Some(history.system));
    let world = client.world.clone();
    let db = client.db.clone();
    let ship = client.session.int("shipid").unwrap();
    let owner = client.session.int("charid").unwrap();
    let clocks = dao::list(&db, history.hub).await.unwrap();
    let jobs = deadlines::for_source(&db, history.hub).await.unwrap();
    let aux = jobs.iter().find(|job| job.site == history.site).unwrap();
    assert_eq!((aux.epoch, aux.due_at, aux.completed), (history.epoch, history.due_at, false));
    assert!(dao::by_site(&db, history.site).await.unwrap().is_none());
    super::warp(client, history.site).await;
    let rock = world.ball(history.system, history.rock).await.unwrap();
    let radius = world.ball(history.system, ship).await.unwrap().radius;
    super::park(&world, history.system, ship,
        [rock.pos[0] + f64::from(rock.radius + radius) + 100.0, rock.pos[1], rock.pos[2]]).await;
    let cargo = |rows: Vec<items::loading::GameItem>| rows.iter().filter(|item| item.type_id == history.ore).map(|item|item.quantity).sum::<i64>();
    let before = cargo(items::loading::load_items(&db, items::loading::ItemQuery::Location(ship)).await.unwrap());
    let fit = Fit::load_in_space(&db, &world, history.system, owner, ship).await.unwrap();
    assert!(fit.dogma.value(Key::Module(module.0), ATTR_MAX_RANGE) > 0.0);
    let effect = client.sde.types.effects(module.1).iter().find_map(|row| registry::resolve(&client.sde, row.effect_id)
        .filter(|effect| effect.kind == EffectKind::Mining)).expect("Miner I actual mining effect");
    let duration = fit.dogma.value(Key::Module(module.0), effect.attribute(EffectAttribute::Duration).unwrap());
    assert!(duration.is_finite() && duration > 0.0 && duration <= 90_000.0);
    let name = combat::lock_and_start(client, (module.0, effect.id as i32), history.rock, 1).await.expect("original mining target remains present");
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let amount = cargo(items::loading::load_items(&db, items::loading::ItemQuery::Location(ship)).await.unwrap());
            if amount == before + 1 && world.ball(history.system, history.rock).await.is_none() { break; }
            assert!(world.after(history.system, 100).await);
        }
    }).await.expect("real Miner I cycle must deliver and deplete the final owned ore unit");
    combat::dogma(client, "Deactivate", &[Value::Int(module.0), Value::str(&name)]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while state().sites.contains_key(&history.site) { assert!(world.after(history.system, 100).await); }
    }).await.expect("original resource group callback must retire the completed auxiliary");
    assert_eq!(dao::list(&db, history.hub).await.unwrap(), clocks, "auxiliary completion cannot advance or replace an ordinary slot");
    let after_jobs = deadlines::for_source(&db, history.hub).await.unwrap();
    assert!(after_jobs.iter().all(|job| job.site != history.site && jobs.iter().any(|old| old.site == job.site)),
        "an auxiliary never rolls another upgrade or escalation");
    let prior = items::loading::load_items(&db, items::loading::ItemQuery::Id(history.prior_item)).await.unwrap().pop().unwrap();
    assert_eq!((prior.type_id, prior.quantity), (history.ore, 1), "previously collected property survives source-site retirement");
    assert_eq!(cargo(items::loading::load_items(&db, items::loading::ItemQuery::Location(ship)).await.unwrap()), before + 1);
}

pub(super) fn prior(clock: &Clock, effect: &UpgradeEffect) -> Option<(Clock, i64)> {
    let UpgradeEffect::Site { respawn_seconds, selection, .. } = effect else { return None };
    let escalation = selection.escalation.as_ref()?;
    if clock.ordinal < 32 { return None; }
    (clock.ordinal.saturating_sub(20)..clock.ordinal).rev().find_map(|ordinal| {
        let mut prior = clock.clone();
        prior.ordinal = ordinal;
        let age = (clock.ordinal - ordinal) * respawn_seconds;
        (age < escalation.lifetime_seconds
            && spawning::Draw::new(&prior, "clear-escalation").unit() < escalation.chance).then_some((prior, age))
    })
}
