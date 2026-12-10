//! Physical orbital deployment through the ordinary `ship.Drop` inventory path.
//! Mirrors `eveMisc.LaunchFromShip` and `spacecomponents` deploy/activate readers.
//! One transaction moves the real source singleton and creates its reagent silo;
//! publication and the durable activation deadline happen only after commit.
//! An existing customs office is replaced only with an authoritative persisted
//! office-to-planet association. Proximity alone never authorizes asset deletion;
//! an unclassified orbital container therefore refuses deployment.
use infinity_core::{consts::{FLAG_CARGO, GROUP_PLANET, KNOWN_SPACE_SYSTEM_START, WORMHOLE_SYSTEM_START}, time::filetime_now};
use infinity_sde::space_components::skyhooks::{TYPE_SKYHOOK, TYPE_REAGENT_SILO};
use infinity_service::{call::{CallError, db_err}, identity::Identity, items::load_items};
use infinity_storage::dao::{characters::ship, items::{loading::ItemQuery, parent_locks::{LockRequest,LockStrength}}, skyhooks::{self,SkyhookRow}};
use crate::{db::outbox::{Outbox,dispatch_world}, lua, space};
use super::{authority::{self,refused}, model::Resources, production};

pub(crate) async fn deploy(resources: Resources, identity: Identity, source: i64, quantity: i64, behalf: Option<i64>) -> Result<i64, CallError> {
    if quantity != 1 || behalf != Some(identity.corp_id) { return Err(refused()); }
    let policy = lua::content_policy(lua::content::skyhooks::NAMESPACE)?;
    let rules = policy.skyhooks().ok_or_else(refused)?.clone();
    let definition = resources.sde.space_components.skyhook(TYPE_SKYHOOK).ok_or_else(refused)?.clone();
    let current = ship::current(&resources.db, identity.char_id).await.map_err(db_err)?.ok_or_else(refused)?;
    let system = current.system.ok_or_else(refused)?;
    let ship_id = current.ship.ok_or_else(refused)?;
    let map = resources.sde.map.system(system).ok_or_else(refused)?;
    if current.station.is_some() || identity.ship_id != Some(ship_id) || identity.system_id != Some(system)
        || current.corporation != identity.corp_id || !(KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&system)
        || map.faction_id.is_some() || map.security.is_none_or(|v| !v.is_finite() || v > definition.max_security) { return Err(refused()); }
    let sde = resources.sde.clone();
    let position = resources.world.with(system, move |actor| {
        let ball = actor.sampled_ball(ship_id)?;
        if ball.char_id != Some(identity.char_id) || ball.cloak != 0 || ball.mode == space::MODE_WARP { return None; }
        Some(ball.pos)
    }).await.flatten().ok_or_else(refused)?;
    let planet = resources.sde.map.celestials(system).filter(|p| p.group_id == Some(i64::from(GROUP_PLANET)))
        .filter_map(|p| Some((p, [p.x?,p.y?,p.z?])))
        .min_by(|(_,a),(_,b)| space::dist(position,*a).total_cmp(&space::dist(position,*b))).ok_or_else(refused)?;
    let definitions = production::current()?;
    if definitions.resources.planets.binary_search_by_key(&planet.0.item_id,|p|p.planet).is_err() { return Err(refused()); }
    let planet_id = planet.0.item_id;
    let radius = f64::from(resources.sde.celestial_radius(planet.0));
    let direction = space::sub(position,planet.1);
    let length = space::len(direction);
    if !length.is_finite() || length <= 0.0 { return Err(refused()); }
    let clearance = rules.orbit_min_clearance_m.max(radius*rules.orbit_radius_fraction);
    let body_radius=resources.sde.types.get(TYPE_SKYHOOK).and_then(|ty|ty.radius).ok_or_else(refused)?;
    let placed = space::add(planet.1,space::scale(direction,(radius+clearance+body_radius)/length));
    let silo_offset = resources.sde.graphic_locations.get(TYPE_SKYHOOK).iter()
        .find(|v|v.name.as_deref()==Some("siloPlacement")).ok_or_else(refused)?.position;
    let obstacle_sde=resources.sde.clone();
    let obstacle_rules=definition.clone();
    let planet_position=planet.1;
    let clear=resources.world.with(system,move |actor| {
        actor.balls().all(|other| {
            let Some(ty)=obstacle_sde.types.get(other.type_id) else {return true;};
            let Some(other_position)=actor.sample_position(other.id) else {return false;};
            if obstacle_rules.replaces_types.contains(&other.type_id)
                &&space::dist(other_position,planet_position)<=radius+clearance+body_radius+f64::from(other.radius) {return false;}
            let gate_or_station=ty.group_id==Some(infinity_core::consts::GROUP_STARGATE)
                ||ty.group_id.is_some_and(|group|i64::from(group)==infinity_core::consts::GROUP_STATION);
            !gate_or_station||space::dist(placed,other_position)-body_radius-f64::from(other.radius)>=obstacle_rules.stargates_stations_m
        })
    }).await.unwrap_or(false);
    if !clear {return Err(refused());}
    let armed = crate::services::combat::loaded::LoadedHolds::arm(&resources.world,&[(system,ship_id)],refused()).await?;
    let _ship_guard = resources.world.lock_ship(ship_id).await;
    let mut holds = crate::services::combat::loaded::LoadedHolds::lock(&resources.world,armed,refused()).await?;
    let settlement = holds.settlement();
    let now = filetime_now();
    let version = policy.version().to_owned();
    let _admission = lua::admit_content(&policy)?;
    let world = resources.world.clone();
    holds.may_execute();
    let result = resources.db.transaction(|tx,outbox:&mut Outbox| {
        let (sde,definitions,version,settlement,rules) = (sde.clone(),definitions.clone(),version.clone(),settlement.clone(),rules.clone());
        Box::pin(async move {
            if !infinity_storage::dao::corporations::registry::lock_admission(tx,&current.alliance.into_iter().collect::<Vec<_>>(),&[current.corporation],&[identity.char_id]).await.map_err(db_err)? {return Err(refused());}
            authority::manage(tx,identity.char_id,current.corporation).await?;
            infinity_storage::dao::sovereignty::systems::lock(tx,system).await.map_err(db_err)?;
            if skyhooks::list(tx,Some(system),None).await.map_err(db_err)?.iter().any(|row|row.planet_id==planet_id && row.state!="destroyed") { return Err(refused()); }
            let requests = [LockRequest{item_id:ship_id,strength:LockStrength::Update},LockRequest{item_id:source,strength:LockStrength::Update}];
            let locks = infinity_service::items::custody::lock_items(tx,&sde,&requests,&[]).await?;
            settlement.settle_in(tx,outbox).await?;
            settlement.refresh_cargo_on_commit(outbox);
            let item = load_items(tx,&sde,ItemQuery::Id(source)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if item.type_id != TYPE_SKYHOOK || item.owner_id != identity.char_id || item.location_id != ship_id || item.flag_id != FLAG_CARGO || item.quantity < 1 { return Err(refused()); }
            let item_id = if item.quantity>1 { crate::services::inventory::stacks::split_stack(tx,&sde,Some(&locks),&item,1,identity.char_id,ship_id,FLAG_CARGO,true).await? } else {source};
            let item = load_items(tx,&sde,ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            if !infinity_storage::dao::items::sovereignty::place(tx,&item,system,current.corporation,placed).await.map_err(db_err)? {return Err(refused());}
            let has_reagents = definitions.resources.planets.binary_search_by_key(&planet_id,|p|p.planet).ok().is_some_and(|i| !definitions.resources.planets[i].reagents.is_empty());
            let silo_id = if has_reagents { Some(infinity_storage::dao::items::creation::positioned(tx,TYPE_REAGENT_SILO,current.corporation,system,space::add(placed,silo_offset)).await.map_err(db_err)?) } else {None};
            let activation_at = Some(now+definition.activate_seconds*infinity_core::consts::FILETIME_SECOND);
            let row = SkyhookRow {item_id,silo_id,system_id:system,planet_id,corporation_id:current.corporation,alliance_id:current.alliance,take_acl:None,
                active:false,state:"deploying".into(),revision:0,content_version:version,definitions_version:definitions.package_version(),settled_at:now,deployed_at:now,activation_at,
                reinforced_until:None,repair_at:None,window_start:None,window_end:None,window_generation:0,window_announced:false,window_open:false,
                link_character:None,link_ship:None,link_started:None,link_complete:None,link_alerts:0,shield:1.0,armor:1.0,hull:1.0,silo_shield:1.0,x:placed[0],y:placed[1],z:placed[2]};
            skyhooks::insert(tx,&row).await.map_err(db_err)?;
            let defaults=super::settings::defaults(item_id,&rules,None);
            if !skyhooks::settings::save(tx,&defaults).await.map_err(db_err)? {return Err(refused());}
            super::deadlines::schedule(tx,&row).await?;
            let corporation=infinity_storage::dao::corporations::registry::corporation(tx,current.corporation).await.map_err(db_err)?.ok_or_else(refused)?;
            super::notices::event(tx,outbox,&sde,&row,super::notices::DEPLOYED,serde_json::json!({"timeLeft":activation_at.unwrap_or(now)-now,"ownerCorpName":corporation.name,"ownerCorpLinkData":["showinfo",infinity_core::consts::TYPE_CORPORATION,current.corporation]})).await?;
            super::notices::changed_with_definitions(tx,outbox,&row,false,&definitions).await?;
            let item = load_items(tx,&sde,ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refused)?;
            outbox.notify_pilot(identity.char_id,"OnItemChange",vec![infinity_service::items::item_row(&item),marshal::Value::Dict(vec![]),marshal::Value::None]);
            Ok(row)
        })
    },|row,outbox| async move {dispatch_world(row,outbox,&world)}).await;
    if result.is_ok() { holds.commit(&resources.world,&[]).await; }
    let row = result?;
    super::recovery::publish(&resources,&row).await?;
    crate::scheduler::wake();
    Ok(row.item_id)
}

pub(crate) async fn anchor(resources: Resources, identity: Identity, item: i64, unanchor: bool) -> Result<(),CallError> {
    let definition=resources.sde.space_components.skyhook(TYPE_SKYHOOK).ok_or_else(refused)?;
    if (unanchor && !definition.can_unanchor) || (!unanchor && !definition.can_anchor) { return Err(refused()); }
    let activate_seconds=definition.activate_seconds;
    let world=resources.world.clone();
    let row=resources.db.transaction(|tx,outbox:&mut Outbox|Box::pin(async move {
        let before=skyhooks::lock(tx,item).await.map_err(db_err)?.ok_or_else(refused)?;
        authority::manage(tx,identity.char_id,before.corporation_id).await?;
        if identity.system_id!=Some(before.system_id) || before.active || before.reinforced_until.is_some() || before.link_ship.is_some() {return Err(refused());}
        let mut row=before.clone();
        row.state=if unanchor {"unanchored"} else {"deploying"}.into();
        row.activation_at=(!unanchor).then_some(filetime_now()+activate_seconds*infinity_core::consts::FILETIME_SECOND);
        if !skyhooks::save(tx,&before,&row).await.map_err(db_err)? {return Err(refused());}
        row.revision+=1;
        super::deadlines::schedule(tx,&row).await?;
        super::notices::changed(tx,outbox,&row,false).await?;
        Ok(row)
    }),|row,outbox|async move {dispatch_world(row,outbox,&world)}).await?;
    super::recovery::publish(&resources,&row).await?;
    crate::scheduler::wake();
    Ok(())
}
