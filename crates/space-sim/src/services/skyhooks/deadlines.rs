//! Persistent skyhook activation, theft-window, reinforcement and repair deadlines.
//! Calendar jobs survive restart; online links deliberately do not use these jobs.
//! Window samples are frozen once in the committed row, never resampled by reads
//! or a reinforcement-hour preference change. Late jobs never award offline theft.
use std::{sync::Arc,future::Future,pin::Pin};
use infinity_storage::{Executor,dao::skyhooks::{self,SkyhookRow},jobs::Job};
use infinity_service::{call::{CallError,db_err},identity::Identity};
use infinity_core::{consts::{FILETIME_SECOND,FILETIME_HOUR,FILETIME_DAY},time::filetime_now};
use crate::{db::{Db,outbox::{Outbox,dispatch_world}},scheduler,space::World,lua};
use super::{authority,model::Resources,production,notices};

const KIND:&str="skyhook.deadline";
/// `orbitalSkyhook/const.py`: REINFORCE_DURATION_ARMOR_DEFAULT.
pub(crate) const REINFORCE_SECONDS:i64=129600;
/// `orbitalSkyhook/const.py`: DEFAULT_REPAIR_TIMER.
pub(crate) const REPAIR_SECONDS:i64=900;

pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
fn id(item:i64,due:i64)->String {format!("{KIND}:{item}:{due}")}
fn due(row:&SkyhookRow,policy:&lua::content::skyhooks::Policy)->Option<i64> {
    let window=if !row.active {None} else if !row.window_announced {
        row.window_start.map(|at|at-policy.window_announcement_seconds*FILETIME_SECOND)
    } else if !row.window_open {row.window_start} else {row.window_end};
    [row.activation_at,row.reinforced_until,row.repair_at,window].into_iter().flatten().min()
}
pub(crate) async fn schedule(ex:&(impl Executor+?Sized),row:&SkyhookRow)->Result<(),CallError> {
    let policy=lua::retained_skyhooks(&row.content_version)?;
    if let Some(due_at)=due(row,&policy) {
        scheduler::schedule(ex,&Job{id:id(row.item_id,due_at),kind:KIND.into(),due_at,payload:serde_json::json!({"item":row.item_id,"due":due_at}).to_string()}).await.map_err(db_err)?;
    }
    Ok(())
}
pub(crate) async fn cancel(ex:&(impl Executor+?Sized),item:i64)->Result<(),CallError> {
    skyhooks::cancel_jobs(ex,item).await.map_err(db_err)
}
fn alert_id(item:i64,start:i64,wave:i64)->String {format!("{KIND}:{item}:alert:{start}:{wave}")}
pub(crate) async fn schedule_alerts(ex:&(impl Executor+?Sized),row:&SkyhookRow,policy:&lua::content::skyhooks::Policy,friendly:bool)->Result<(),CallError> {
    let start=row.link_started.ok_or_else(authority::refused)?;
    let end=row.link_complete.ok_or_else(authority::refused)?;
    for (wave,delay) in std::iter::once(0).chain(policy.link_alert_delay_seconds).enumerate() {
        let wave=wave as i64;
        let due_at=start+delay*FILETIME_SECOND;
        if due_at>=end {continue;}
        let jumps=if friendly {policy.friendly_alert_jumps}else{wave};
        scheduler::schedule(ex,&Job{id:alert_id(row.item_id,start,wave),kind:KIND.into(),due_at,
            payload:serde_json::json!({"item":row.item_id,"start":start,"wave":wave,"jumps":jumps,"alert":true}).to_string()}).await.map_err(db_err)?;
    }
    Ok(())
}
/// Sample one future nonoverlapping preferred-hour window. Random variates are
/// captured before transaction retry and the resulting start/end are persisted.
pub(crate) fn sample(row:&mut SkyhookRow,hour:i64,policy:&lua::content::skyhooks::Policy,now:i64,entropy:[f64;2]) {
    let anchor=row.window_start.unwrap_or(now).max(now)+policy.window_mean_seconds*FILETIME_SECOND;
    let preferred=anchor.div_euclid(FILETIME_DAY)*FILETIME_DAY+hour*FILETIME_HOUR;
    let gaussian=(-2.0*entropy[0].ln()).sqrt()*(std::f64::consts::TAU*entropy[1]).cos();
    let start=preferred+(gaussian*policy.window_sigma_seconds as f64*FILETIME_SECOND as f64).round() as i64;
    row.window_start=Some(start);
    row.window_end=Some(start+policy.window_duration_seconds*FILETIME_SECOND);
    row.window_generation+=1;
    row.window_announced=false;
    row.window_open=false;
}
fn entropy()->Result<[f64;2],CallError> {
    use rand::SeedableRng;
    use rand_distr::{Distribution,Open01};
    let mut seed:<rand::rngs::StdRng as SeedableRng>::Seed=Default::default();
    getrandom::fill(&mut seed).map_err(|error|db_err(anyhow::anyhow!("skyhook entropy: {error}")))?;
    let mut rng=rand::rngs::StdRng::from_seed(seed);
    Ok([Open01.sample(&mut rng),Open01.sample(&mut rng)])
}
/// Generate a legal nonoverlapping window, rejecting only extreme samples.
fn next_window(row:&mut SkyhookRow,hour:i64,policy:&lua::content::skyhooks::Policy,now:i64)->Result<(),CallError> {
    let after=row.window_end.unwrap_or(now).max(now)+policy.window_announcement_seconds*FILETIME_SECOND;
    let before=row.clone();
    loop {
        *row=before.clone();
        sample(row,hour,policy,now,entropy()?);
        if row.window_start.is_some_and(|start|start>after) {return Ok(());}
    }
}
fn handle(db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let payload:serde_json::Value=serde_json::from_str(&job.payload)?;
        let item=payload.get("item").and_then(|v|v.as_i64()).ok_or_else(||anyhow::anyhow!("invalid skyhook deadline"))?;
        if job.kind!=KIND {anyhow::bail!("invalid skyhook job kind");}
        let resources=Resources{db,sde:world.sde().clone(),world};
        if payload.get("alert").and_then(|v|v.as_bool())==Some(true) {
            let start=payload.get("start").and_then(|v|v.as_i64()).ok_or_else(||anyhow::anyhow!("invalid skyhook alert start"))?;
            let wave=payload.get("wave").and_then(|v|v.as_i64()).ok_or_else(||anyhow::anyhow!("invalid skyhook alert wave"))?;
            let jumps=payload.get("jumps").and_then(|v|v.as_i64()).ok_or_else(||anyhow::anyhow!("invalid skyhook alert reach"))?;
            if job.id!=alert_id(item,start,wave) {anyhow::bail!("invalid skyhook alert identity");}
            return notices::alert(&resources,item,start,wave,jumps).await.map_err(|e|anyhow::anyhow!("skyhook link alert: {e:?}"));
        }
        if job.id!=id(item,job.due_at) {anyhow::bail!("invalid skyhook job identity");}
        advance(&resources,item,filetime_now()).await.map_err(|e|anyhow::anyhow!("skyhook deadline: {e:?}"))?;
        Ok(())
    })
}
pub(crate) async fn advance(resources:&Resources,item:i64,now:i64)->Result<(),CallError> {
    let Some(expected)=skyhooks::read(&resources.db,item).await.map_err(db_err)? else {return Ok(());};
    let policy=lua::retained_skyhooks(&expected.content_version)?;
    let (definitions,_admission)=production::mechanical_current()?;
    let hp_endpoint=if expected.repair_at.is_some_and(|at|at<=now)||expected.reinforced_until.is_some_and(|at|at<=now) {
        Some(super::recovery::Endpoint::acquire(resources,&expected).await?)
    } else {None};
    let (latest,local):(Option<i64>,Vec<i64>)=resources.world.with(expected.system_id,move |s| {
        (s.skyhook_last_hit(item),s.pilots().filter_map(|ball|ball.char_id).collect())
    }).await.unwrap_or_default();
    let latest=hp_endpoint.as_ref().and_then(|held|held.last_hit).or(latest);
    let checkpoint=hp_endpoint.as_ref().map(super::recovery::Endpoint::checkpoint);
    let settings=skyhooks::settings::read(&resources.db,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let mut planned=expected.clone();
    if expected.window_end.is_none_or(|end|end<=now) {next_window(&mut planned,settings.reinforce_hour,&policy,now)?;}
    let network=crate::services::workforce::network::Prepared::prepare(&resources.db,&[expected.system_id]).await?;
    let den=crate::services::mercenary_dens::production::prepare_system(&resources.db,expected.system_id).await?;
    let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (expected,policy,definitions,planned,sde,local,checkpoint)=(expected.clone(),policy.clone(),definitions.clone(),planned.clone(),resources.sde.clone(),local.clone(),checkpoint.clone());
        let network=network.clone();
        let den=den.clone();
        Box::pin(async move {
            if let Some(den)=&den {den.fence(tx).await?;}
            let corporations=checkpoint.as_ref().map_or_else(Vec::new,|value|value.source_corporations());
            let actors=checkpoint.as_ref().map_or_else(Vec::new,|value|value.source_actors());
            infinity_storage::dao::projects::admission::source(tx,&corporations,&actors).await.map_err(db_err)?;
            if !network.admit(tx,&[],&[],&[]).await? {return Err(authority::refused());}
            let workforce=network.prelock(tx).await?;
            let Some(before)=skyhooks::lock(tx,item).await.map_err(db_err)? else {return Ok(None);};
            if before.revision!=expected.revision {return Err(authority::refused());}
            let mut row=before.clone();
            let changed=production::settle_in(tx,&mut row,now,&definitions).await?;
            if row.activation_at.is_some_and(|at|at<=now) {
                row.activation_at=None;row.active=true;row.state="shield_vulnerable".into();
                notices::event(tx,outbox,&sde,&row,notices::ONLINE,serde_json::json!({})).await?;
                let recipients:std::collections::BTreeSet<_>=infinity_storage::dao::alliances::pilots(tx,None,Some(row.corporation_id)).await.map_err(db_err)?.into_iter().chain(local).collect();
                for character in recipients {
                    outbox.notify_pilot(character,"OnSkyhookFirstActivation",vec![marshal::Value::Int(row.item_id),marshal::Value::Int(row.planet_id)]);
                }
            }
            if row.reinforced_until.is_some_and(|at|at<=now) {
                row.reinforced_until=None;row.state="armor_vulnerable".into();row.repair_at=Some(now+REPAIR_SECONDS*FILETIME_SECOND);
            }
            if row.repair_at.is_some_and(|at|at<=now) {
                let repair=latest.map(|at|at+REPAIR_SECONDS*FILETIME_SECOND).unwrap_or(row.repair_at.unwrap_or(now));
                if repair>now {row.repair_at=Some(repair);} else {
                    row.repair_at=None;row.shield=1.0;row.armor=1.0;row.hull=1.0;row.state="shield_vulnerable".into();
                    checkpoint.as_ref().ok_or_else(authority::refused)?.persist(tx,outbox,true,now).await?;
                }
            }
            if before.reinforced_until.is_some()&&row.reinforced_until.is_none()&&row.repair_at.is_some() {
                checkpoint.as_ref().ok_or_else(authority::refused)?.persist(tx,outbox,false,now).await?;
            }
            if row.active {
                if row.window_end.is_none_or(|end|end<=now) {
                    if row.window_end.is_some() {notices::window(outbox,&row,"Ended")?;}
                    super::theft::clear(&mut row);
                    row.window_start=planned.window_start;row.window_end=planned.window_end;row.window_generation=planned.window_generation;
                    row.window_announced=false;row.window_open=false;
                }
                if !row.window_announced&&row.window_start.is_some_and(|at|at-policy.window_announcement_seconds*FILETIME_SECOND<=now) {
                    row.window_announced=true;notices::window(outbox,&row,"Scheduled")?;
                }
                if !row.window_open&&row.window_start.is_some_and(|at|at<=now)&&row.window_end.is_some_and(|at|now<at) {
                    row.window_open=true;notices::window(outbox,&row,"Started")?;
                    notices::event(tx,outbox,&sde,&row,notices::WINDOW_STARTED,serde_json::json!({})).await?;
                }
            }
            if before.active!=row.active {
                if let Some(den)=&den {crate::services::mercenary_dens::transitions::dependency(tx,outbox,item,row.active,false,now,den).await?;}
            }
            if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
            row.revision+=1;
            schedule(tx,&row).await?;
            notices::changed(tx,outbox,&row,changed).await?;
            workforce.reconcile(tx,outbox,&sde,&definitions).await?;
            Ok(Some(row))
        })
    },|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    if let Some(row)=row {
        if let Some(endpoint)=hp_endpoint {endpoint.publish(row).await?;}
        else {super::recovery::publish(resources,&row).await?;}
    }
    scheduler::wake();
    Ok(())
}
pub(crate) async fn admin_window(resources:Resources,identity:Identity,item:i64,start:i64,end:i64)->Result<(),CallError> {
    authority::gm(&resources.db,identity.char_id).await?;
    if start<filetime_now()||end<=start {return Err(authority::refused());}
    let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox|Box::pin(async move {
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(authority::refused)?;
        let mut row=before.clone();row.window_start=Some(start);row.window_end=Some(end);row.window_generation+=1;row.window_announced=true;row.window_open=false;
        super::theft::clear(&mut row);
        if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(authority::refused());}
        row.revision+=1;notices::window(outbox,&row,"Scheduled")?;schedule(tx,&row).await?;Ok(row)
    }),|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    super::recovery::publish(&resources,&row).await?;scheduler::wake();Ok(())
}
