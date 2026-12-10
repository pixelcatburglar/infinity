//! Real consumers over a lawful historical ONLINE/due source fixture. Only
//! initial durable inputs are selected; intervals, rolls and spawn outcomes use
//! the production worker. These scenarios do not claim natural elapsed waiting.
use super::*;
#[cfg(feature = "tests-gateway")]
use crate::lua::content::sov_upgrades::SiteFamily;
#[cfg(feature = "tests-gateway")]
use crate::services::sov_upgrades::{allocation::AllocationCause, model::{ONLINE, PENDING}, simulation::State as UpgradeState};
#[cfg(feature = "tests-gateway")]
use infinity_core::time::filetime_ticks_from_seconds;
#[cfg(feature = "tests-gateway")]
use infinity_storage::dao::{sov_upgrades as upgrade_dao, items};
use std::time::Duration;
#[cfg(feature = "tests-gateway")]
mod loot;
#[cfg(feature = "tests-gateway")]
mod combat_cycle;
#[cfg(feature = "tests-gateway")]
mod mining_history;
#[cfg(all(feature="tests-ships",feature="tests-combat"))]
mod container_policy;

#[cfg(feature = "tests-gateway")]
pub(in crate::services) struct Seed {
    pub type_id:i32, pub module:Option<(i64,i32)>, history:Option<mining_history::History>,
    pub combat_loadout:Option<crate::services::tests::fixture::combat::Loadout>,
}
#[cfg(feature = "tests-gateway")]
/// Share applicability and cost ordering between native-capacity planning and
/// installation. Planning has no budget yet; installation uses the real one.
pub(in crate::services) fn select_definition<'a>(
    sde:&infinity_sde::Sde,definitions:&'a crate::lua::content::sov_upgrades::Definitions,
    system:i64,family:SiteFamily,budget:Option<(i64,i64)>,
) -> &'a crate::lua::content::sov_upgrades::UpgradeDefinition {
    definitions.upgrades.iter().filter(|definition|
        budget.is_none_or(|(power,workforce)|definition.power_required<=power && definition.workforce_required<=workforce)
        && definition.effects.iter().any(|effect|
            matches!(effect,UpgradeEffect::Site {family:value,..} if *value==family)
            && spawning::applies(sde,definitions,system,effect).unwrap()))
        .min_by_key(|definition|(definition.workforce_required,definition.power_required,definition.type_id))
        .expect("an applicable site upgrade must fit the actual native capacity fixture")
}

#[cfg(feature = "tests-gateway")]
/// Legal initial history spans prior completed generations; it is not a clock
/// rewrite after onlining. The real allocation kernel checks the actual budget.
pub(in crate::services) async fn initial(r: &crate::services::sovereignty::Resources, hub: i64,
    family: SiteFamily, owner: i64, ship: i64, old_module: i64, station:i64) -> Seed {
    let source = crate::services::sov_upgrades::authority::hub(&r.db, hub).await.unwrap();
    ensure_loaded(&r.db, &r.world, source.system.system_id).await.unwrap();
    let state = UpgradeState::load(&r.db, hub).await.unwrap().unwrap();
    assert!(state.upgrades.is_empty());
    let definition=select_definition(&r.sde,&state.definitions,source.system.system_id,family,
        Some((state.row.power,state.row.workforce))).clone();
    let type_id = definition.type_id;
    let now = filetime_now();
    let sde = r.sde.clone();
    let layout_pin=crate::lua::content_policy("exploration_dungeons").unwrap();
    let source_layouts=layout_pin.exploration_dungeons().unwrap().clone();
    let result = r.db.transaction(|tx, outbox: &mut Outbox| {
        let (definition, source, sde, source_layouts) = (definition.clone(), source.clone(), sde.clone(), source_layouts.clone());
        Box::pin(async move {
            infinity_storage::dao::sovereignty::systems::lock(tx, source.system.system_id).await.map_err(db_err)?;
            let mut state = UpgradeState::load(tx, hub).await?.unwrap();
            let installed = items::sov_upgrades::install(tx, hub, source.owner_id, type_id, None).await.map_err(db_err)?;
            let upgrade = upgrade_dao::Upgrade { hub, type_id, item: installed, priority: 0,
                configured_online: true, power_state: PENDING, startup_paid: false };
            upgrade_dao::insert_upgrade(tx, &upgrade).await.map_err(db_err)?;
            state.upgrades.push(upgrade);
            for fuel in &definition.fuel {
                state.fuels.insert(fuel.type_id, upgrade_dao::Fuel { hub, type_id:fuel.type_id,
                    amount: fuel.startup + fuel.per_hour * 24, debt:0, rate:0 });
            }
            state.allocate(AllocationCause::External);
            assert_eq!(state.upgrades[0].power_state, ONLINE, "fixture must fit real local resources");
            let mut history=None;
            for (index, effect) in definition.effects.iter().enumerate() {
                let UpgradeEffect::Site { count, first_spawn_seconds, respawn_seconds, selection, .. } = effect else { continue };
                for slot in 0..*count {
                    let mut clock = Clock { hub, type_id, effect_index:index as i64, slot, epoch:state.row.epoch,
                        eligible:true, next_spawn_at:now, spawned_at:None, ordinal:0, site_id:None };
                    // Choose legitimate prior-generation inputs for the actual
                    // 0.05 clear sampler, never replace its result or probability.
                    if let Some(escalation) = &selection.escalation {
                        let first=if family==SiteFamily::Mining {32}else{0};
                        clock.ordinal = (first..1024).find(|ordinal| {
                            let mut initial=clock.clone();initial.ordinal=*ordinal;
                            let mut next = initial.clone(); next.ordinal += 1;
                            if spawning::Draw::new(&next, "clear-escalation").unit() >= escalation.chance { return false; }
                            if family==SiteFamily::Mining && mining_history::prior(&initial,effect).is_none() {return false;}
                            if family != SiteFamily::Exploration { return true; }
                            let (_,normal)=spawning::select(&sde,&state.definitions,source.system.system_id,effect,None,
                                &mut spawning::Draw::new(&initial,"layout")).unwrap();
                            if sde.dungeons.get(normal).unwrap().archetype!=Some(ARCHETYPE_DATA) { return true; }
                            let (_,extra)=spawning::select(&sde,&state.definitions,source.system.system_id,effect,Some(normal),
                                &mut spawning::Draw::new(&next,"escalation-layout")).unwrap();
                            let layout=&source_layouts.sites[&extra];
                            layout.rooms.iter().flat_map(|room|room.objects.iter()).filter(|object|
                                object.role==crate::lua::content::exploration_dungeons::ObjectRole::Container).count()==7
                                && layout.loot_choices.iter().any(|choice|choice.blueprint.as_ref().is_some_and(|copy|copy.runs==1))
                        }).expect("bounded deterministic lawful source history");
                    }
                    if clock.ordinal > 0 { clock.spawned_at = Some(now - filetime_ticks_from_seconds(*respawn_seconds)); }
                    assert!(source.system.claim_time.unwrap() <= now - filetime_ticks_from_seconds(first_spawn_seconds * (clock.ordinal + 1)));
                    dao::insert(tx, &clock).await.map_err(db_err)?;
                    if family==SiteFamily::Mining && history.is_none()
                        && spawning::applies(&sde,&state.definitions,source.system.system_id,effect)? {
                        history=Some(mining_history::initial(tx,&sde,&state.definitions,source.system.system_id,
                            &clock,effect,owner,station,now).await?);
                    }
                }
            }
            let module = if family == SiteFamily::Mining {
                Some(mining_history::equip(tx,&sde,owner,ship,old_module).await?)
            } else {None};
            let combat_loadout=if matches!(family,SiteFamily::MinorThreat|SiteFamily::MajorThreat) {
                use crate::services::tests::fixture::combat::{equip_loadout,Profile};
                Some(equip_loadout(tx,&sde,owner,ship,Some(old_module),Profile::Rail).await?)
            } else {None};
            state.persist(tx, outbox, &source, false).await?;
            Ok::<_, CallError>((module, history, combat_loadout))
        })
    }, |result, outbox: Outbox| async move { crate::db::outbox::dispatch_world(result, outbox, &r.world) }).await.unwrap();
    if let Some(history)=&result.1 {mining_history::publish(&r.db,&r.world,history).await.unwrap();}
    Seed { type_id, module:result.0, history:result.1, combat_loadout:result.2 }
}

#[cfg(feature = "tests-gateway")]
/// Positive materializer fixture, separate from the natural upgrade-roll phase.
/// Every candidate is a complete Site returned by the production constructor;
/// choose its actual immutable ID before any persistence, arrival or loot exists.
pub(in crate::services) async fn prepared_blueprint(
    r:&crate::services::sovereignty::Resources,hub:i64,normal_site:i64,
) -> (i64,i64,V3) {
    let normal=state().sites[&normal_site].clone();
    let source=crate::services::sov_upgrades::authority::hub(&r.db,hub).await.unwrap();
    let upgrade=UpgradeState::load(&r.db,hub).await.unwrap().unwrap();
    let clock=dao::list(&r.db,hub).await.unwrap().into_iter().find(|clock|
        matches!(spawning::effect(&upgrade.definitions,clock),Ok(UpgradeEffect::Site {selection,..})
            if selection.candidates.contains(&normal.dungeon_id.unwrap()))).unwrap();
    let site=r.db.transaction(|tx,_:&mut Outbox<()>| {
        let (definitions,clock,sde)=(upgrade.definitions.clone(),clock.clone(),r.sde.clone());
        Box::pin(async move {
            let effect=spawning::effect(&definitions,&clock)?;
            let UpgradeEffect::Site {selection,..}=effect else {unreachable!()};
            for _ in 0..1024 {
                let site=spawning::prepare(tx,&sde,&definitions,source.system.system_id,&clock,effect,normal.dungeon_id).await?;
                let layout=dungeons::definition(&site)?;
                assert_eq!(layout.special_loot_chance,0.1);
                let containers:Vec<_>=layout.rooms.iter().flat_map(|room|room.objects.iter()
                    .filter(|object|object.role==crate::lua::content::exploration_dungeons::ObjectRole::Container)
                    .map(move |object|(room.id,object.id))).collect();
                assert_eq!(containers.len(),7);
                let (room,object)=*containers.last().unwrap();
                let sample=crate::lua::content::exploration_dungeons::distribution::object_sample;
                let choice=(sample(site.id,room,object,0,"special-choice")*layout.loot_choices.len() as f64) as usize;
                if sample(site.id,room,object,0,"special-chance")>=layout.special_loot_chance
                    || !layout.loot_choices[choice].blueprint.as_ref().is_some_and(|copy|copy.runs==1) {
                    continue; // Discard only an unpersisted, uninstantiated prepared value.
                }
                save_site(tx,&site).await?;
                site_deadline(tx,hub,clock.type_id,clock.epoch,site.id,
                    filetime_now()+filetime_ticks_from_seconds(selection.escalation.as_ref().unwrap().lifetime_seconds),false).await?;
                return Ok::<_,CallError>(site);
            }
            Err(CallError::Internal(anyhow::anyhow!("no actual prepared identity selected the published BPC draw within the fixture bound")))
        })
    },|site,_:Outbox<()>|async move {Ok(site)}).await.unwrap();
    // Use the normal durable provenance, region, scanner and arrival consumers.
    restore_sites(&r.db,&[site.id]).await.unwrap();
    r.world.system(site.system).await.unwrap();
    dungeons::install_regions(&r.world,&site).await.unwrap();
    state().sites.insert(site.id,site.clone());
    broadcast_sites(&r.world,site.system,std::slice::from_ref(&site),&[]).await;
    eprintln!("prepared BPC positive fixture: hub={hub} epoch={} type={} ordinal={} site={} system={} dungeon={:?} content={:?}",
        clock.epoch,clock.type_id,clock.ordinal,site.id,site.system,site.dungeon_id,site.content_version);
    (site.id,site.system,site.pos)
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn generated(db: &Db, world: &Arc<World>, hub: i64, type_id: i32) -> (i64, i64, V3) {
    let settings = infinity_config::scheduler::SchedulerConfig::default();
    let (shutdown, stopped) = tokio::sync::watch::channel(false);
    let runner = crate::scheduler::runner::start(db.clone(), world.clone(), crate::services::scheduler_registrations(), settings, stopped).unwrap();
    let id = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let clock = dao::list(db, hub).await.unwrap().into_iter().find(|clock| clock.type_id == type_id
                && clock.site_id.is_some_and(|id| state().sites.get(&id).is_some_and(|site| site.strength_attr == STRENGTH_RADAR || site.kind == Kind::Anomaly)));
            if let Some(id) = clock.and_then(|clock|clock.site_id) { break id; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await;
    shutdown.send(true).unwrap(); runner.await.unwrap();
    let id = id.expect("real scheduler must publish the due source slot");
    let site = state().sites[&id].clone();
    (id, site.system, site.pos)
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn warp(client: &mut Client, site_id: i64) {
    let site = state().sites[&site_id].clone();
    let original_role = client.login.role;
    client.login.role |= infinity_core::consts::ROLE_QA;
    super::super::dispatch(client, &Call { request: None, service:"scanMgr",method:"QAScanSites",
        args:&[Value::tuple([Value::str(&site.target)])],kwargs:&Value::Dict(Vec::new()),bound:false,bind_params:None }).await.unwrap().unwrap();
    client.login.role = original_role;
    super::super::warp_to_scan(client, &site.target, 0.0, None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if state().sites.get(&site_id).is_some_and(|site| site.run.instantiated && !site.run.loading) { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("real scan warp exit must instantiate the versioned site");
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn combat(client:&mut Client,site_id:i64,loadout:&crate::services::tests::fixture::combat::Loadout) {
    combat_cycle::exercise(client,site_id,loadout).await;
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn mining(client: &mut Client, site_id: i64, module: (i64, i32)) {
    use crate::services::{fit::Fit,effects::{registry::{self,EffectAttribute},EffectKind}};
    use crate::services::tests::fixture::combat;
    let site = state().sites[&site_id].clone();
    let target = site.containers.as_ref().unwrap()[0];
    let rock = client.world.ball(site.system, target).await.unwrap();
    let ship = client.session.int("shipid").unwrap();
    let ship_radius = client.world.ball(site.system, ship).await.unwrap().radius;
    let point = [rock.pos[0] + f64::from(rock.radius + ship_radius) + 100.0,rock.pos[1],rock.pos[2]];
    park(&client.world, site.system, ship, point).await;
    let owner = client.session.int("charid").unwrap();
    let fit = Fit::load_in_space(&client.db,&client.world,site.system,owner,ship).await.unwrap();
    let effect=client.sde.types.effects(module.1).iter().find_map(|row|
        registry::resolve(&client.sde,row.effect_id).filter(|effect|effect.kind==EffectKind::Mining)).unwrap();
    let duration=fit.dogma.value(infinity_dogma::Key::Module(module.0),effect.attribute(EffectAttribute::Duration).unwrap());
    assert!(duration.is_finite() && duration>0.0 && duration<=90_000.0,"observe the real fitted mining cycle, never shorten it");
    let before=items::loading::capacity_snapshot(&client.db,ship).await.unwrap().items.iter()
        .filter(|item|item.type_id==rock.type_id).map(|item|item.quantity).sum::<i64>();
    let name=combat::lock_and_start(client,(module.0,effect.id as i32),target,1).await.expect("original mining target remains present");
    tokio::time::timeout(Duration::from_secs(120),async {
        loop {
            let amount=items::loading::capacity_snapshot(&client.db,ship).await.unwrap().items.iter()
                .filter(|item|item.type_id==rock.type_id).map(|item|item.quantity).sum::<i64>();
            if amount>before {break;}
            assert!(client.world.after(site.system,100).await);
        }
    }).await.expect("actual player mining activation must deliver the upgrade site's real ore");
    combat::dogma(client,"Deactivate",&[Value::Int(module.0),Value::str(&name)]).await.unwrap();
}

pub(in crate::services) async fn park(world:&World,system:i64,ship:i64,position:V3) {
    world.with(system, move |actor|actor.command(ship, move |ball,_,_| { ball.pos=position;ball.vel=[0.0;3];ball.speed_fraction=0.0;ball.mode=crate::space::MODE_STOP;Vec::new() })).await.unwrap();
    assert!(world.after(system, 1_000).await);
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn exploration(client:&mut Client,hub:i64,site_id:i64) -> (i64,i64,V3) {
    let before = dao::by_site(&client.db, site_id).await.unwrap().unwrap();
    let infrastructure = upgrade_dao::read(&client.db, hub).await.unwrap().unwrap();
    let definitions = crate::lua::retained_sov_upgrades(&infrastructure.definition_version).unwrap();
    let UpgradeEffect::Site { selection, .. } = spawning::effect(&definitions,&before).unwrap() else { panic!("site effect") };
    let escalation_ids = &selection.escalation.as_ref().unwrap().candidates;
    let site = state().sites[&site_id].clone();
    let containers = site.containers.as_ref().unwrap().clone();
    for container in &containers {
        super::super::container_hacked(&client.db,&client.world,*container,client.session.int("charid").unwrap(),
            fact_context(client, FactOrigin::Natural)).await.unwrap();
    }
    let escalation = tokio::time::timeout(Duration::from_secs(30), async {
        'search: loop {
            for row in deadlines::for_source(&client.db, hub).await.unwrap() {
                if row.site != site_id && !row.completed {
                    let candidate = state().sites.get(&row.site).cloned();
                    if let Some(site) = candidate.filter(|site|site.strength_attr == STRENGTH_RADAR
                        && site.dungeon_id.is_some_and(|id|escalation_ids.contains(&id))) { break 'search site; }
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("real detector completion must publish the selected lawful escalation roll");
    let retired = infinity_storage::dao::exploration::lock_site(&client.db,site_id).await.unwrap().unwrap();
    assert_eq!(retired.hacked, containers, "earned old containers survive source-slot replacement");
    let before_jobs: Vec<_> = deadlines::for_source(&client.db,hub).await.unwrap().into_iter().map(|row|row.site).collect();
    super::super::sites::replace_site(&client.db,&client.world,site_id).await.unwrap();
    let after_jobs: Vec<_> = deadlines::for_source(&client.db,hub).await.unwrap().into_iter().map(|row|row.site).collect();
    assert_eq!(after_jobs,before_jobs,"old generic callback must not reroll escalation");
    (escalation.id,escalation.system,escalation.pos)
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn take_escalation(client:&mut Client,site_id:i64) {
    take_extra(client,site_id,false).await;
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn take_blueprint(client:&mut Client,site_id:i64) {
    take_extra(client,site_id,true).await;
}

#[cfg(feature = "tests-gateway")]
async fn take_extra(client:&mut Client,site_id:i64,blueprint:bool) {
    let site = state().sites[&site_id].clone();
    let target = *site.containers.as_ref().unwrap().last().unwrap();
    let ball = client.world.ball(site.system,target).await.unwrap();
    let ship = client.session.int("shipid").unwrap();
    park(&client.world,site.system,ship,[ball.pos[0]+f64::from(ball.radius)+100.0,ball.pos[1],ball.pos[2]]).await;
    if blueprint {loot::take_last_blueprint(client,site_id).await;}
    else {loot::take_last_container(client,site_id).await;}
    let deadline = tokio::time::timeout(Duration::from_secs(30),async {
        loop {
            if let Some(row) = deadlines::site(&client.db,site_id).await.unwrap().filter(|row|row.completed) { break row; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await.expect("extra escalation completion must preserve its earned-loot window");
    assert!(deadline.due_at > filetime_now());
    super::super::sites::replace_site(&client.db,&client.world,site_id).await.unwrap();
    assert!(infinity_storage::dao::exploration::lock_site(&client.db,site_id).await.unwrap().is_some());
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn cleanup_generated(db:&Db,world:&World,system:i64,baseline:&HashSet<i64>) {
    let added:Vec<_>=infinity_storage::dao::exploration::sites(db,system).await.unwrap().into_iter()
        .filter(|site|!baseline.contains(&site.id)).map(|site|site.id).collect();
    for id in added {
        db.transaction(|tx,_:&mut Outbox<()>|Box::pin(async move {
            dao::retire(tx,id).await.map_err(db_err)?;
            Ok::<_,CallError>(())
        }),|(),_:Outbox<()>|async{Ok(())}).await.unwrap();
        remove(world,id).await;
    }
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) fn applicable(sde:&Sde,definitions:&crate::lua::content::sov_upgrades::Definitions,system:i64,effect:&UpgradeEffect)->bool {
    spawning::applies(sde,definitions,system,effect).unwrap()
}

#[cfg(feature = "tests-gateway")]
pub(in crate::services) async fn finish_mining(client:&mut Client,seed:&mut Seed) {
    mining_history::exercise(client,seed.module.unwrap(),seed.history.take().unwrap()).await;
}
