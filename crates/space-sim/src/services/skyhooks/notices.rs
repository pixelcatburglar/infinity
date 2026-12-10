//! Post-commit skyhook gateway updates and durable owner notifications.
//! Mirrors `sovereignty/skyhook/client/notice_listener.py` and
//! `notifications/common/formatters/skyhook.py`. Durable notifications use the
//! existing notification center; ephemeral gateway delivery never grants assets.
use infinity_storage::{Executor, dao::{alliances, skyhooks::{self, SkyhookRow}}};
use infinity_service::call::{db_err, CallError};
use crate::{db::outbox::Outbox, gateway::{notices::{GatewayNotice, producer_error}, skyhooks::wire}, lua::content::sov_infrastructure::Definitions};
use infinity_wire::protocol::target_group::Target;
use prost_reflect::DynamicMessage;

/// `notificationconst.py`: structures group, including orbital skyhooks.
const GROUP_STRUCTURES: i32 = 7;
/// `notificationconst.py`: SkyhookOnline through SkyhookDeployed.
pub(crate) const ONLINE: i32 = 281;
pub(crate) const LOST_SHIELD: i32 = 282;
pub(crate) const UNDER_ATTACK: i32 = 283;
pub(crate) const DESTROYED: i32 = 284;
pub(crate) const DEPLOYED: i32 = 285;
/// `notificationconst.py`: link and theft-window notifications.
pub(crate) const LINK_STARTED: i32 = 6030;
pub(crate) const WINDOW_STARTED: i32 = 6031;

fn gateway<X>(outbox: &mut Outbox<X>, row: &SkyhookRow, message: DynamicMessage) -> Result<(), CallError> {
    let system=u32::try_from(row.system_id).map_err(db_err)?;
    let corporation=u32::try_from(row.corporation_id).map_err(db_err)?;
    for target in [Target::SolarSystem(system), Target::Corporation(corporation)] {
        outbox.notify_gateway(GatewayNotice::new(target, &message).map_err(producer_error)?);
    }
    Ok(())
}
pub(crate) async fn changed<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, row: &SkyhookRow, definitions_changed: bool) -> Result<(), CallError> {
    let definitions = super::production::retained(&row.definitions_version)?;
    changed_with_definitions(ex, outbox, row, definitions_changed, &definitions).await
}
pub(crate) async fn changed_with_definitions<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, row: &SkyhookRow, definitions_changed: bool, definitions: &std::sync::Arc<Definitions>) -> Result<(), CallError> {
    let stocks = skyhooks::stocks(ex, row.item_id).await.map_err(db_err)?;
    if definitions_changed { gateway(outbox, row, wire::definitions_notice(row, definitions).map_err(db_err)?)?; }
    gateway(outbox, row, wire::simulation_notice(row, &stocks).map_err(db_err)?)?;
    gateway(outbox, row, wire::activation_notice(row).map_err(db_err)?)?;
    gateway(outbox, row, wire::workforce_notice(row, definitions).map_err(db_err)?)?;
    let mut local=Vec::new();
    for other in skyhooks::list(ex,Some(row.system_id),None).await.map_err(db_err)? {
        if other.state=="destroyed" {continue;}
        let data=if other.definitions_version==definitions.package_version() {definitions.clone()} else {super::production::retained(&other.definitions_version)?};
        let stocks=skyhooks::stocks(ex,other.item_id).await.map_err(db_err)?;
        local.push(super::model::Projection{row:other,stocks,definitions:data});
    }
    let notice=wire::all_local_notice(row.system_id,&local).map_err(db_err)?;
    outbox.notify_gateway(GatewayNotice::new(Target::SolarSystem(u32::try_from(row.system_id).map_err(db_err)?),&notice).map_err(producer_error)?);
    Ok(())
}
pub(crate) fn window<X>(outbox: &mut Outbox<X>, row: &SkyhookRow, kind: &str) -> Result<(), CallError> {
    gateway(outbox, row, wire::window_notice(row, kind).map_err(db_err)?)
}

/// The caller owns the guarded lifecycle transition in this transaction.
pub(crate) async fn event<X: Send>(ex: &(impl Executor + ?Sized), outbox: &mut Outbox<X>, sde: &infinity_sde::Sde, row: &SkyhookRow, kind: i32, extra: serde_json::Value) -> Result<(), CallError> {
    let planet_type=sde.map.celestial(row.planet_id).and_then(|planet|planet.type_id).ok_or_else(super::authority::refused)?;
    let mut data = serde_json::json!({"itemID":row.item_id,"typeID":infinity_sde::space_components::skyhooks::TYPE_SKYHOOK,
        "solarsystemID":row.system_id,"planetID":row.planet_id,"isActive":row.active,
        "skyhookShowInfoData":["showinfo",infinity_sde::space_components::skyhooks::TYPE_SKYHOOK,row.item_id],
        "planetShowInfoData":["showinfo",planet_type,row.planet_id]});
    if let (Some(data), Some(extra)) = (data.as_object_mut(), extra.as_object()) { data.extend(extra.iter().map(|(k,v)|(k.clone(),v.clone()))); }
    let data = data.to_string();
    let recipients: std::collections::BTreeSet<_> = alliances::pilots(ex, None, Some(row.corporation_id)).await.map_err(db_err)?.into_iter().collect();
    for character in recipients { infinity_service::notifications::post(ex, outbox, character, kind, GROUP_STRUCTURES, row.corporation_id, &data).await?; }
    Ok(())
}

/// Capture current authenticated online recipients over the real stargate graph.
fn nearby(resources:&super::model::Resources,system:i64,jumps:i64,linker:i64)->Vec<i64> {
    let mut visited=std::collections::BTreeSet::from([system]);
    let mut frontier=vec![system];
    for _ in 0..jumps {
        let mut next=Vec::new();
        for source in frontier {for &destination in resources.sde.map.jumps(source) {
            if visited.insert(destination) {next.push(destination);}
        }}
        frontier=next;
    }
    let mut recipients:Vec<_>=resources.world.online_sessions().into_iter()
        .filter(|session|session.character_id!=linker&&session.system_id.is_some_and(|id|visited.contains(&id)))
        .map(|session|session.character_id).collect();
    recipients.sort_unstable();recipients.dedup();recipients
}

/// A finite, guarded alert boundary; the row bit and durable posts commit together.
pub(crate) async fn alert(resources:&super::model::Resources,item:i64,started:i64,wave:i64,jumps:i64)->Result<(),CallError> {
    let Some(row)=skyhooks::read(&resources.db,item).await.map_err(db_err)? else {return Ok(());};
    let now=infinity_core::time::filetime_now();
    if row.link_started!=Some(started)||row.link_complete.is_none_or(|at|now>=at)||row.link_alerts&(1<<wave)!=0 {return Ok(());}
    let live=resources.world.with(row.system_id,move |s|s.skyhook_link_proof(item,started)).await.flatten();
    let Some(link)=live else {return Err(db_err(anyhow::anyhow!("skyhook link publication pending")));};
    let recipients=nearby(resources,row.system_id,jumps,link.character);
    let world=resources.world.clone();
    resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (recipients,link)=(recipients.clone(),link.clone());
        Box::pin(async move {
            let Some(before)=skyhooks::lock(tx,item).await.map_err(db_err)? else {return Ok(());};
            if before.link_started!=Some(started)||before.link_alerts&(1<<wave)!=0
                ||!link.live.load(std::sync::atomic::Ordering::Acquire)||before.link_complete.is_none_or(|at|now>=at) {return Ok(());}
            let remaining=(link.complete-now).max(0);
            let minute=infinity_core::consts::SECONDS_PER_MINUTE*infinity_core::consts::FILETIME_SECOND;
            let data=serde_json::json!({"reminderNumber":wave,"planetID":before.planet_id,"characterID":link.character,
                "linkTime":started,"remainingMinutes":remaining/minute+i64::from(remaining%minute!=0)}).to_string();
            for character in recipients {infinity_service::notifications::post(tx,outbox,character,LINK_STARTED,GROUP_STRUCTURES,link.character,&data).await?;}
            let mut after=before.clone();after.link_alerts|=1<<wave;
            if !skyhooks::save(tx,&before,&after).await.map_err(db_err)? {return Err(super::authority::refused());}
            Ok(())
        })
    },|value,outbox|async move {crate::db::outbox::dispatch_world(value,outbox,&world)}).await
}
