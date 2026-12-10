//! Real online theft continuation of the shared deployment/acquisition flow.
//! Runs under the production host after its one actual activation deadline;
//! normal friendly completion waits the real policy duration. No row corruption,
//! future clock, synthetic link receipt or offline completion is used.
use super::{fixture::Fixture,skyhook_fixture};
use crate::services::{skyhooks::{self as service,model::Resources},combat::damage::{self,DamageSource},inventory::{access::Container,movement}};
use infinity_storage::dao::{skyhooks,items::{self,loading::ItemQuery}};
use infinity_core::{consts::{FILETIME_SECOND,FLAG_CARGO},time::filetime_now};
use std::{collections::BTreeSet,sync::Arc};
use std::{future::Future,time::Duration};
use tokio::time::Instant;

async fn diagnostic(r:&Resources,item:i64)->String {
    let Some(row)=skyhooks::read(&r.db,item).await.unwrap() else {return format!("item={item} missing");};
    let system=row.system_id;let silo=row.silo_id;let ship=row.link_ship;
    let actor=r.world.with(system,move |s| {
        let hp=silo.and_then(|id|s.combat_health_scalars(id));
        let link=s.skyhook_row(item).map(|row|(row.revision,row.window_open,row.window_generation,row.link_ship,row.link_started,row.link_complete));
        let pilot=ship.and_then(|id|s.sampled_ball(id)).map(|ball|(ball.id,ball.mode,ball.cloak,ball.pos));
        let gap=ship.zip(silo).and_then(|(ship,silo)|s.sampled_ball(ship).zip(s.sampled_ball(silo)))
            .map(|(a,b)|(crate::space::dist(a.pos,b.pos)-f64::from(a.radius)-f64::from(b.radius)).max(0.0));
        let phase=ship.and_then(|id|s.combat_phase(id));
        let proof=s.skyhook_row(item).and_then(|row|row.link_started).and_then(|start|s.skyhook_link_proof(item,start))
            .map(|link|(link.ship,link.membership,link.pending,link.live.load(std::sync::atomic::Ordering::Acquire)));
        (s.now_ms(),hp,link,pilot,gap,phase,proof)
    }).await;
    format!("item={item} silo={silo:?} system={system} db=(revision={},state={},window={}/{},generation={},ship={:?},started={:?},complete={:?}) actor={actor:?}",
        row.revision,row.state,row.window_open,row.window_end.unwrap_or(0),row.window_generation,row.link_ship,row.link_started,row.link_complete)
}

async fn stage<T>(r:&Resources,item:i64,name:&str,budget:Duration,work:impl Future<Output=T>)->T {
    let started=Instant::now();
    eprintln!("skyhook stage START {name} item={item} budget={budget:?}");
    match tokio::time::timeout(budget,work).await {
        Ok(value)=>{
            let state=tokio::time::timeout(Duration::from_secs(5),diagnostic(r,item)).await;
            eprintln!("skyhook stage END {name} elapsed={:?} state={state:?}",started.elapsed());
            value
        }
        Err(_)=>{
            let state=tokio::time::timeout(Duration::from_secs(5),diagnostic(r,item)).await;
            panic!("skyhook stage TIMEOUT {name} elapsed={:?} state={state:?}",started.elapsed());
        }
    }
}

/// Observe the original admitted lifetime even after the live link was removed.
/// These are raw values, not a second implementation of production admission.
async fn original_link(r:&Resources,system:i64,link:&crate::space::skyhooks::links::Link)->String {
    let (item,silo,ship,character,membership,corporation,started,complete,generation,range)=
        (link.parent,link.silo,link.ship,link.character,link.membership,link.corporation,link.started,link.complete,link.window_generation,link.range);
    let live=link.live.clone();
    let observed=r.world.with(system,move |s| {
        let parent=s.skyhook_row(item).map(|row|format!("revision={} active={} corp={} window_open={} generation={} end={:?} link_ship={:?} started={:?} complete={:?}",
            row.revision,row.active,row.corporation_id,row.window_open,row.window_generation,row.window_end,row.link_ship,row.link_started,row.link_complete));
        let vessel=s.sampled_ball(ship).map(|ball|format!("id={} char={:?} mode={} cloak={} raw_pos={:?} sampled_pos={:?} sampled_vel={:?} radius={} massive={} goto={:?} throttle={} segment_acceleration={:?}",
            ball.id,ball.char_id,ball.mode,ball.cloak,s.ball(ship).map(|raw|raw.pos),ball.pos,ball.vel,ball.radius,ball.massive,ball.goto,ball.speed_fraction,ball.segment_acceleration));
        let target=s.sampled_ball(silo).map(|ball|format!("id={} mode={} pos={:?} vel={:?} radius={} massive={}",
            ball.id,ball.mode,ball.pos,ball.vel,ball.radius,ball.massive));
        let gap=s.sampled_ball(ship).zip(s.sampled_ball(silo))
            .map(|(a,b)|crate::space::dist(a.pos,b.pos)-f64::from(a.radius)-f64::from(b.radius));
        let overlaps=s.sampled_ball(ship).map(|me|s.balls().filter(|other|other.id!=ship&&other.massive).filter_map(|other| {
            let pos=s.sample_position(other.id)?;
            let gap=crate::space::dist(me.pos,pos)-f64::from(me.radius)-f64::from(other.radius);
            (gap<=0.0).then_some((other.id,other.char_id,other.mode,other.radius,pos,gap))
        }).collect::<Vec<_>>());
        format!("actor_ms={} actor_filetime={} wall_filetime={} collisions={} original_live={} parent={parent:?} ship={vessel:?} silo={target:?} gap={gap:?} actual_membership={:?} pilot_ball={:?} phase={:?} valid_original_proof={} massive_overlaps={overlaps:?}",
            s.now_ms(),infinity_core::time::filetime_from_unix_ms(s.now_ms()),filetime_now(),infinity_config::game().space.collisions,
            live.load(std::sync::atomic::Ordering::Acquire),s.combat_membership_generation(ship),s.pilot_ball(character).map(|ball|ball.id),
            s.combat_phase(ship),s.skyhook_link_proof(item,started).is_some())
    }).await;
    format!("original=(item={item},silo={silo},ship={ship},character={character},membership={membership},corp={corporation},started={started},complete={complete},generation={generation},range={range}) actual={observed:?}")
}

async fn completed(r:&Resources,expected:&skyhooks::SkyhookRow) {
    let started=Instant::now();
    let system=expected.system_id;let item=expected.item_id;
    let proof=r.world.with(system,{let start=expected.link_started.unwrap();move |s|s.skyhook_link_proof(item,start)}).await.flatten()
        .unwrap_or_else(||panic!("original admitted link already absent: item={item} ship={:?} started={:?} generation={}",expected.link_ship,expected.link_started,expected.window_generation));
    let mut previous=original_link(r,system,&proof).await;
    eprintln!("skyhook original link monitor START elapsed={:?} {previous}",started.elapsed());
    loop {
        let row=skyhooks::read(&r.db,item).await.unwrap().unwrap();
        let current=original_link(r,system,&proof).await;
        if row.link_ship.is_none() {
            assert!(!row.window_open,"link cancelled before a successful pickup transaction; elapsed={:?}\nprevious={previous}\ncurrent={current}\n{}",
                started.elapsed(),diagnostic(r,item).await);
            eprintln!("skyhook original link monitor END elapsed={:?} previous={previous} current={current}",started.elapsed());
            break;
        }
        assert_eq!((row.link_ship,row.link_started,row.window_generation),
            (expected.link_ship,expected.link_started,expected.window_generation),
            "link replaced before completion; elapsed={:?}\nprevious={previous}\ncurrent={current}\n{}",started.elapsed(),diagnostic(r,item).await);
        previous=current;
        assert!(r.world.after(system,100).await);
    }
}

/// Reuse the entire online continuation with a legal initially active orbital;
/// deployment/activation remains covered by the separate complete player flow.
pub(super) async fn short(f:&Fixture) {
    let (r,item)=skyhook_fixture::runtime_ready(f).await;
    stage(&r,item,"initial normal restore",Duration::from_secs(30),
        service::recovery::restore(&r.db,&r.sde,&r.world)).await.unwrap();
    run(f,&r,item).await;
    let _resource_restore=skyhook_fixture::publish_definitions(f,&r,item).await;
    skyhook_fixture::transfer_to_restart_owner(f,&r,item).await;
}

async fn open(f:&Fixture,r:&Resources,item:i64) {
    let policy=crate::lua::content_policy(crate::lua::content::skyhooks::NAMESPACE).unwrap();
    let start=filetime_now()+FILETIME_SECOND;
    service::deadlines::admin_window(r.clone(),f.identity(0),item,start,start+policy.skyhooks().unwrap().window_duration_seconds*FILETIME_SECOND).await.unwrap();
    skyhook_fixture::wait_until(start).await;
    service::deadlines::advance(r,item,filetime_now()).await.unwrap();
}
async fn attack_silo(f:&Fixture,r:&Resources,silo:i64) {
    let system=f.ids.systems[0];let ship=f.ids.ships[0];let character=f.ids.characters[0];
    let generation=crate::space::targeting::next_generation();
    let mut sequence=0;
    let began=Instant::now();
    loop {
        let (max,health)=r.world.with(system,move |s|s.combat_health_scalars(silo)).await.flatten().expect("actual silo health disappeared");
        if health[0]<max[0]*0.1 {
            eprintln!("skyhook silo attack complete elapsed={:?} silo={silo} attempts={sequence} shield={}/{}",began.elapsed(),health[0],max[0]);
            break;
        }
        sequence+=1;
        let weak=Arc::downgrade(&r.world);
        let attempt=r.world.with(system,move |s| {
            s.prepare_combat_source(ship,None,None,None,infinity_service::facts::FactOrigin::Natural,generation,sequence,1,
                move |s|s.pilot_ball(character).is_some_and(|ball|ball.id==ship))
                .map(|facts|crate::services::effects::space_source::PreparedCombatAttempt::new(facts,weak,system))
        }).await.expect("attack actor disappeared").expect("real combat source refused");
        let resonance=r.world.with(system,move |s|s.resident_fit(silo,|fit,_|fit.dogma.value(infinity_dogma::Key::Ship,infinity_core::consts::dogma::ATTR_SHIELD_EM_DAMAGE_RESONANCE))).await.flatten().expect("silo resonance disappeared");
        assert!(resonance>0.0);
        let source=DamageSource{attacker_id:Some(character),source_ship_id:Some(ship),facts:Some(attempt.facts()),..Default::default()};
        let hit=damage::apply_damage_guarded(&r.db,&r.world,system,silo,[max[0]/resonance,0.0,0.0,0.0],source,false,|_|true).await.unwrap().unwrap();
        assert!(!hit.lethal,"the silo cannot be destroyed independently of the parent");
        eprintln!("skyhook silo attack elapsed={:?} silo={silo} attempt={sequence} shield_before={}/{} dealt={} depleted={}",
            began.elapsed(),health[0],max[0],hit.dealt,hit.dealt==0.0);
        drop(attempt);
        if hit.dealt==0.0 {assert!(r.world.after(system,infinity_core::time::seconds_to_ms(20.0)).await);}
    }
}

async fn prefix(r:&Resources,system:i64) {
    let (tx,rx)=tokio::sync::oneshot::channel();
    r.world.with(system,move |s|s.queue_destiny_flush(tx)).await.unwrap();
    rx.await.unwrap();
}

/// Two fixed, separated outer-side fixture berths, not a placement search.
/// A tangent plane beyond the body is conservative without copying the
/// production sphere-exit calculation used to eject the can.
pub(super) async fn berth(f:&Fixture,r:&Resources,item:i64,pilot:usize,at_silo:bool) {
    use crate::space::{sub,add,scale,norm,cross,dot,dist};
    let system=f.ids.systems[0];let ship=f.ids.ships[pilot];
    let source_system=f.identity(pilot).system_id.expect("berth pilot has no current system");
    let radius=r.world.with(source_system,move |s|s.ball(ship).map(|ball|f64::from(ball.radius)))
        .await.flatten().expect("berth pilot ship missing from its current system actor");
    let range=r.sde.space_components.silo(infinity_sde::space_components::skyhooks::TYPE_REAGENT_SILO).unwrap().range_m;
    let position=r.world.with(system,move |s|->Result<_,String> {
        let parent=s.sampled_ball(item).ok_or_else(||format!("parent {item} disappeared"))?;
        let silo_id=s.skyhook_row(item).and_then(|row|row.silo_id).ok_or_else(||format!("parent {item} lost silo"))?;
        let silo=s.sampled_ball(silo_id).ok_or_else(||format!("silo {silo_id} disappeared"))?;
        let offset=sub(silo.pos,parent.pos);let axis=norm(offset);
        let position=if at_silo {
            let basis=if axis[0].abs()<0.9 {[1.0,0.0,0.0]}else{[0.0,1.0,0.0]};
            let side=norm(cross(axis,basis));
            let direction=norm(add(axis,scale(side,if pilot==0 {0.5}else{-0.5})));
            let clearance=(range/4.0).min(infinity_core::consts::MAX_CARGO_CONTAINER_TRANSFER_DISTANCE/2.0);
            let distance=(f64::from(silo.radius)+radius+clearance)
                .max(f64::from(parent.radius)+radius+clearance-dot(offset,direction));
            let position=add(silo.pos,scale(direction,distance));
            let gap=dist(position,silo.pos)-radius-f64::from(silo.radius);
            if !(gap>=0.0&&gap<range) {return Err(format!("fixed legal silo berth must satisfy actual link range: gap={gap} range={range}"));}
            position
        } else {
            add(parent.pos,scale(axis,-(f64::from(parent.radius)+radius+infinity_core::consts::DRONE_SCOOP_RANGE/2.0)))
        };
        for other in s.balls().filter(|ball|ball.id!=ship&&ball.massive) {
            let center=s.sample_position(other.id).ok_or_else(||format!("obstacle {} disappeared",other.id))?;
            let gap=dist(position,center)-radius-f64::from(other.radius);
            if gap<=0.0 {return Err(format!("fixture berth overlaps massive item={} gap={gap}",other.id));}
        }
        Ok(position)
    }).await.expect("berth actor disappeared").expect("invalid fixture berth");
    f.install_pilot(pilot,0,position).await;
    prefix(r,system).await;
    // Observe two actual native motion boundaries, rather than assume an
    // installed STOP ball is immune to the collision solver.
    for _ in 0..2 {
        assert!(r.world.after(system,infinity_core::time::MILLISECONDS_PER_SECOND as u64).await);
        prefix(r,system).await;
        r.world.with(system,move |s|->Result<(),String> {
            let ball=s.sampled_ball(ship).ok_or_else(||format!("berth ship {ship} disappeared"))?;
            if (ball.mode,ball.speed_fraction,ball.vel)!=(crate::space::MODE_STOP,0.0,[0.0;3]) {
                return Err(format!("legal berth must remain physically stationary: ship={ship} pos={:?} acceleration={:?} mode={} throttle={} vel={:?}",
                    ball.pos,ball.segment_acceleration,ball.mode,ball.speed_fraction,ball.vel));
            }
            for other in s.balls().filter(|other|other.id!=ship&&other.massive) {
                let center=s.sample_position(other.id).ok_or_else(||format!("obstacle {} disappeared",other.id))?;
                let gap=dist(ball.pos,center)-f64::from(ball.radius)-f64::from(other.radius);
                if gap<=0.0 {return Err(format!("stationary berth touched massive item={} gap={gap}",other.id));}
            }
            if at_silo {
                let silo_id=s.skyhook_row(item).and_then(|row|row.silo_id).ok_or_else(||format!("parent {item} lost silo"))?;
                let silo=s.sampled_ball(silo_id).ok_or_else(||format!("silo {silo_id} disappeared"))?;
                let gap=dist(ball.pos,silo.pos)-f64::from(ball.radius)-f64::from(silo.radius);
                if !(gap>=0.0&&gap<range) {return Err(format!("stable link berth gap={gap} range={range}"));}
            }
            Ok(())
        }).await.expect("berth actor disappeared").expect("unstable fixture berth");
    }
}
async fn pickup(r:&Resources,f:&Fixture,root:i64) {
    let ship=f.ids.ships[0];
    let system=f.ids.systems[0];
    let character=f.ids.characters[0];
    let meta=items::persistent_debris::get(&r.db,root).await.unwrap().expect("pickup root has no durable debris identity");
    let stored=items::loot_rights::root(&r.db,root).await.unwrap().expect("pickup root has no durable inventory identity");
    assert_eq!(stored.location_id,system,"pickup root belongs to a different system");
    assert!(filetime_now()<meta.expires_at,"new pickup root is already expired: root={root} created={} expires={}",meta.created_at,meta.expires_at);
    eprintln!("skyhook pickup publication START root={root} location={} created={} expires={} wall={}",
        stored.location_id,meta.created_at,meta.expires_at,filetime_now());
    let present=tokio::time::timeout(Duration::from_secs(25),async {
        loop {
            let (can,pilot,ship_present)=r.world.with(system,move |s|
                (s.ball(root).map(|ball|(ball.radius,ball.pos)),s.pilot_ball(character).map(|ball|ball.id),s.contains(ship)))
                .await.expect("pickup system actor disappeared while awaiting publication");
            assert_eq!(pilot,Some(ship),"pickup pilot binding disappeared while awaiting root={root}");
            assert!(ship_present,"pickup ship disappeared while awaiting root={root}");
            if can.is_some() {break;}
            assert!(r.world.after(system,infinity_core::time::MILLISECONDS_PER_SECOND as u64).await,
                "actor stopped while waiting for actual root publication");
        }
    }).await;
    if present.is_err() {
        let last=tokio::time::timeout(Duration::from_secs(2),async {
            let meta=items::persistent_debris::get(&r.db,root).await;
            let stored=items::loot_rights::root(&r.db,root).await;
            let actor=r.world.with(system,move |s|(s.contains(root),s.contains(ship),s.pilot_ball(character).map(|ball|ball.id))).await;
            (meta.map(|row|row.map(|row|(row.created_at,row.expires_at))),stored.map(|row|row.map(|row|row.location_id)),actor)
        }).await;
        panic!("pickup root publication timed out: root={root} system={system} last={last:?}");
    }
    prefix(r,system).await;
    let (radius,position)=r.world.with(system,move |s|->Result<_,String> {
        let can=s.sampled_ball(root).ok_or_else(||format!("root {root} disappeared after birth prefix"))?;
        for other in s.balls().filter(|ball|ball.id!=root&&(ball.massive||ball.type_id==infinity_sde::space_components::skyhooks::TYPE_REAGENT_SILO)) {
            let center=s.sample_position(other.id).ok_or_else(||format!("obstacle {} disappeared",other.id))?;
            let clearance=crate::space::dist(can.pos,center)-f64::from(can.radius)-f64::from(other.radius);
            if clearance<0.0 {return Err(format!("published pickup root intersects physical geometry: root={root} obstacle={} clearance={clearance}",other.id));}
        }
        Ok((can.radius,can.pos))
    }).await.expect("pickup actor disappeared").expect("invalid published root geometry");
    eprintln!("skyhook pickup publication COMPLETE root={root} radius={radius} position={position:?}");
    let gap=move |s:&mut crate::space::System| {
        let (source,target)=s.sampled_ball(ship).zip(s.sampled_ball(root))?;
        Some((crate::space::dist(source.pos,target.pos)-f64::from(source.radius)-f64::from(target.radius)).max(0.0))
    };
    let distance=r.world.with(system,gap).await.flatten().expect("pickup ship/root disappeared after birth");
    assert!(distance.is_finite());
    if distance>infinity_core::consts::MAX_CARGO_CONTAINER_TRANSFER_DISTANCE {
        crate::services::ship::movement(&f.identity(0),&r.world,Some(system),
            crate::space::system::navigation::NavigationCommand::Follow{target:root,range:(infinity_core::consts::MAX_CARGO_CONTAINER_TRANSFER_DISTANCE/2.0) as f32}).await.unwrap();
        prefix(r,system).await;
        loop {
            let distance=r.world.with(system,gap).await.flatten().expect("pickup ship/root disappeared during real approach");
            if distance<=infinity_core::consts::MAX_CARGO_CONTAINER_TRANSFER_DISTANCE {break;}
            assert!(r.world.after(system,infinity_core::time::MILLISECONDS_PER_SECOND as u64).await);
        }
    }
    assert!(r.world.with(system,gap).await.flatten().expect("pickup ship/root disappeared before inventory move")<=infinity_core::consts::MAX_CARGO_CONTAINER_TRANSFER_DISTANCE,
        "real navigation must reach ordinary pickup distance");
    let children=items::loading::load_items(&r.db,ItemQuery::Location(root)).await.unwrap();
    assert!(!children.is_empty());
    let (sender,_)=tokio::sync::mpsc::unbounded_channel();
    for item in children {
        let moved=movement::move_item(&f.identity(0),&r.db,&r.world,&r.sde,Some(f.ids.systems[0]),sender.clone(),&Container::Item(f.ids.ships[0]),item.item_id,Some(root),Some(FLAG_CARGO),Some(item.quantity)).await.unwrap().unwrap();
        let row=items::loading::load_items(&r.db,ItemQuery::Id(moved)).await.unwrap().pop().unwrap();
        assert_eq!((row.owner_id,row.location_id,row.flag_id),(f.ids.characters[0],f.ids.ships[0],FLAG_CARGO));
    }
    assert!(items::loading::load_items(&r.db,ItemQuery::Location(root)).await.unwrap().is_empty());
}
pub(super) async fn run(f:&Fixture,r:&Resources,item:i64) {
    eprintln!("skyhook runtime continuation START item={item}");
    let row=skyhooks::read(&r.db,item).await.unwrap().unwrap();let silo=row.silo_id.unwrap();let system=row.system_id;
    stage(r,item,"pilot at parent surface",Duration::from_secs(30),berth(f,r,item,0,false)).await;
    let mut notices=skyhook_fixture::online(f,0);
    stage(r,item,"reservation boundaries",Duration::from_secs(30),crate::space::skyhooks::access_tests::boundaries(r,&f.identity(0),item)).await;
    stage(r,item,"pilot at legal silo surface",Duration::from_secs(30),berth(f,r,item,0,true)).await;
    stage(r,item,"open and real GM stocks",Duration::from_secs(30),async {
        open(f,r,item).await;skyhook_fixture::modify(f,r,item,10,10).await;
    }).await;
    assert!(stage(r,item,"full shield refusal",Duration::from_secs(30),service::theft::initiate(r.clone(),f.identity(0),silo,false)).await.is_err(),"full silo shield must refuse a link");
    stage(r,item,"first silo attack",Duration::from_secs(180),attack_silo(f,r,silo)).await;
    // The non-ACL pilot gets the hostile duration; a real movement action
    // cancels it without paying surplus into either cargo or a container.
    stage(r,item,"hostile pilot at separated silo surface",Duration::from_secs(30),berth(f,r,item,2,true)).await;
    stage(r,item,"hostile admission",Duration::from_secs(30),service::theft::initiate(r.clone(),f.identity(2),silo,false)).await.unwrap();
    let hostile=skyhooks::read(&r.db,item).await.unwrap().unwrap();
    let policy=crate::lua::retained_content(crate::lua::content::skyhooks::NAMESPACE,&hostile.content_version).unwrap();
    assert_eq!(hostile.link_complete.unwrap()-hostile.link_started.unwrap(),policy.skyhooks().unwrap().hostile_link_seconds*FILETIME_SECOND);
    let roots:BTreeSet<_>=items::loot_rights::positioned_roots(&r.db,system).await.unwrap().into_iter().map(|root|root.item_id).collect();
    crate::services::ship::movement(&f.identity(2),&r.world,Some(system),crate::space::system::navigation::NavigationCommand::Direction([1.0,0.0,0.0])).await.unwrap();
    stage(r,item,"hostile movement cancellation",Duration::from_secs(30),async {
        loop {
            let current=skyhooks::read(&r.db,item).await.unwrap().unwrap();
            assert_eq!(current.window_generation,hostile.window_generation,"hostile window replaced while cancelling");
            if current.link_ship.is_none(){break;}
            assert!(r.world.after(system,100).await);
        }
    }).await;
    assert!(items::loot_rights::positioned_roots(&r.db,system).await.unwrap().iter().all(|root|roots.contains(&root.item_id)));
    let before=service::queries::get(r.clone(),f.identity(0),item).await.unwrap();
    stage(r,item,"friendly admission",Duration::from_secs(30),service::theft::initiate(r.clone(),f.identity(0),silo,false)).await.unwrap();
    let running=skyhooks::read(&r.db,item).await.unwrap().unwrap();
    assert_eq!(running.link_complete.unwrap()-running.link_started.unwrap(),policy.skyhooks().unwrap().friendly_link_seconds*FILETIME_SECOND);
    let pvp_notice=std::iter::from_fn(||notices.try_recv().ok()).any(|(name,_)|name=="OnPvpTimerUpdate");
    assert!(pvp_notice,"actual accepted link must publish its PvP timer");
    stage(r,item,"real friendly link and pickup commit",Duration::from_secs(u64::try_from(policy.skyhooks().unwrap().friendly_link_seconds).unwrap()+30),completed(r,&running)).await;
    let after=skyhooks::read(&r.db,item).await.unwrap().unwrap();
    let stock=skyhooks::stocks(&r.db,item).await.unwrap();
    let new:Vec<_>=items::loot_rights::positioned_roots(&r.db,system).await.unwrap().into_iter().filter(|root|!roots.contains(&root.item_id)).collect();
    assert_eq!(new.len(),1);let root=new[0].item_id;
    let dropped=items::loading::load_items(&r.db,ItemQuery::Location(root)).await.unwrap();
    for original in &before.stocks {
        let definition=before.definitions.resources.planets.iter().find(|p|p.planet==row.planet_id).unwrap().reagents.iter().find(|reagent|reagent.type_id==original.type_id).unwrap();
        let mut expected=original.clone();service::production::advance(&mut expected,definition,after.settled_at-before.row.settled_at).unwrap();
        let actual=stock.iter().find(|s|s.type_id==original.type_id).unwrap();
        assert_eq!(actual.secure,expected.secure,"theft preserves the entire secure bay");
        let in_container=dropped.iter().filter(|item|i64::from(item.type_id)==original.type_id).map(|item|item.quantity).sum::<i64>();
        assert_eq!(actual.surplus+in_container,expected.surplus,"all surplus becomes a real pickup exactly once");
    }
    stage(r,item,"friendly physical inventory pickup",Duration::from_secs(30),pickup(r,f,root)).await;
    // The real GM quick route still performs the same shield/window/asset checks.
    stage(r,item,"quick window and stocks",Duration::from_secs(30),async {
        open(f,r,item).await;skyhook_fixture::modify(f,r,item,10,10).await;
    }).await;
    stage(r,item,"quick silo attack",Duration::from_secs(180),attack_silo(f,r,silo)).await;
    let roots:BTreeSet<_>=items::loot_rights::positioned_roots(&r.db,system).await.unwrap().into_iter().map(|root|root.item_id).collect();
    stage(r,item,"quick admission",Duration::from_secs(30),service::theft::initiate(r.clone(),f.identity(0),silo,true)).await.unwrap();
    let quick=skyhooks::read(&r.db,item).await.unwrap().unwrap();
    assert_eq!(quick.link_complete.unwrap()-quick.link_started.unwrap(),policy.skyhooks().unwrap().quick_link_seconds*FILETIME_SECOND);
    stage(r,item,"real quick link and pickup commit",Duration::from_secs(u64::try_from(policy.skyhooks().unwrap().quick_link_seconds).unwrap()+30),completed(r,&quick)).await;
    let new:Vec<_>=items::loot_rights::positioned_roots(&r.db,system).await.unwrap().into_iter().filter(|root|!roots.contains(&root.item_id)).collect();
    assert_eq!(new.len(),1);stage(r,item,"quick physical inventory pickup",Duration::from_secs(30),pickup(r,f,new[0].item_id)).await;
    assert!(r.world.with(system,move |s|s.skyhook_row(item).is_some_and(|row|row.link_ship.is_none())).await.unwrap());
}
