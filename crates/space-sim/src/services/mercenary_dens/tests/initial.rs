//! Complete saved snapshots, committed before their first normal actor load.
//! The orphan's 17 units are historical input; the active den starts with zero
//! and only normal persistent settlement may generate its extraction stock.
use super::{Fixture,resources,service};
use infinity_storage::dao::{items,skyhooks,mercenary_dens};
use infinity_core::{consts::{FILETIME_SECOND,mercenary_dens::TYPE_TEMPERATE_PLANET},time::filetime_now};

async fn online_hook(ex:&impl infinity_storage::Executor,sde:&infinity_sde::Sde,owner:(i64,i64),planet:i64,now:i64)->skyhooks::SkyhookRow {
    let definitions=crate::services::skyhooks::production::current().unwrap();
    let policy=crate::lua::content_policy("skyhooks").unwrap();let rules=policy.skyhooks().unwrap();
    let body=sde.map.celestial(planet).unwrap();let radius=f64::from(sde.celestial_radius(body));
    let position=[body.x.unwrap()+radius+rules.orbit_min_clearance_m.max(radius*rules.orbit_radius_fraction),body.y.unwrap(),body.z.unwrap()];
    let system=body.solar_system_id.unwrap();let type_id=infinity_sde::space_components::skyhooks::TYPE_SKYHOOK;
    let item=items::creation::positioned(ex,type_id,owner.0,system,position).await.unwrap();
    let row=skyhooks::SkyhookRow {item_id:item,silo_id:None,system_id:system,planet_id:planet,
        corporation_id:owner.0,alliance_id:Some(owner.1),take_acl:None,active:true,
        state:"shield_vulnerable".into(),revision:0,content_version:policy.version().into(),
        definitions_version:definitions.package_version(),settled_at:now,deployed_at:now-86400*FILETIME_SECOND,
        activation_at:None,reinforced_until:None,repair_at:None,window_start:None,window_end:None,
        window_generation:0,window_announced:false,window_open:false,link_character:None,link_ship:None,
        link_started:None,link_complete:None,link_alerts:0,shield:1.0,armor:1.0,hull:1.0,silo_shield:1.0,
        x:position[0],y:position[1],z:position[2]};
    skyhooks::insert(ex,&row).await.unwrap();
    skyhooks::settings::save(ex,&crate::services::skyhooks::settings::defaults(item,rules,None)).await.unwrap();
    row
}
pub(super) async fn hooks(f:&Fixture)->Vec<skyhooks::SkyhookRow> {
    let definitions=crate::services::skyhooks::production::current().unwrap();
    let systems:std::collections::BTreeSet<_>=f.ids.systems.into_iter().chain(f.ids.network_systems).filter(|id|*id!=0).collect();
    let planets:Vec<_>=definitions.resources.planets.iter().filter(|p|p.workforce>0&&p.reagents.is_empty()
        &&f.resources.sde.map.celestial(p.planet).is_some_and(|c|systems.contains(&c.solar_system_id.unwrap_or(0))
            &&c.type_id==Some(i64::from(TYPE_TEMPERATE_PLANET)))).take(2).map(|p|p.planet).collect();
    assert_eq!(planets.len(),2,"the shared fixture needs two temperate workforce planets");
    let mut result=Vec::new();
    for planet in planets {
        result.push(online_hook(&f.resources.db,&f.resources.sde,(f.ids.corps[0],f.ids.alliances[0]),planet,filetime_now()).await);
    }
    crate::services::skyhooks::recovery::restore(&f.resources.db,&f.resources.sde,&f.resources.world).await.unwrap();
    result
}
pub(super) struct ColdSite {
    pub(super) parent:skyhooks::SkyhookRow,pub(super) saved_at:i64,
}
pub(super) struct Historical {
    pub(super) orphan:i64,pub(super) producer:i64,pub(super) parent:i64,pub(super) system:i64,
}
pub(super) async fn site(f:&Fixture,excluded:&[i64])->ColdSite {
    let r=resources(f);let now=filetime_now();
    let systems:std::collections::BTreeSet<_>=f.ids.systems.into_iter().chain(f.ids.network_systems).filter(|id|*id!=0).collect();
    let definitions=crate::services::skyhooks::production::current().unwrap();
    let mut site=None;
    for planet in definitions.resources.planets.iter().filter(|p|p.workforce>0&&p.reagents.is_empty()) {
        let body=r.sde.map.celestial(planet.planet).unwrap();let system=body.solar_system_id.unwrap();
        if !systems.contains(&system)||excluded.contains(&system)||body.type_id!=Some(i64::from(TYPE_TEMPERATE_PLANET))
            ||r.world.with(system,|_|()).await.is_some() {continue;}
        site=Some((system,planet.planet));break;
    }
    let (system,planet)=site.expect("a distinct tracked cold system with a real temperate workforce planet");
    let sde=r.sde.clone();let owner=(f.ids.corps[0],f.ids.alliances[0]);
    let parent=r.db.transaction(|tx,_:&mut ()| {let sde=sde.clone();Box::pin(async move {
        Ok::<_,infinity_storage::Error>(online_hook(tx,&sde,owner,planet,now).await)
    })},|value,()|async {Ok(value)}).await.unwrap();
    assert!(r.world.with(system,|_|()).await.is_none(),"only the parent/network are prepared before the paid scene");
    ColdSite {parent,saved_at:now}
}
pub(super) async fn historical(f:&Fixture,site:&ColdSite)->Historical {
    use infinity_core::consts::dogma::{ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE};
    let r=resources(f);let policy=service::production::current().unwrap();
    let parent=skyhooks::read(&r.db,site.parent.item_id).await.unwrap().unwrap();
    let system=parent.system_id;let planet=parent.planet_id;
    assert!(parent.active&&parent.corporation_id==f.ids.corps[0]&&parent.alliance_id==Some(f.ids.alliances[0]));
    assert!(r.world.with(system,|_|()).await.is_none(),"no personal den or saved HP is inserted into a live actor");
    let now=filetime_now();let sde=r.sde.clone();let character=f.ids.characters[0];
    let historical=r.db.transaction(|tx,_:&mut ()| {let (sde,policy,parent)=(sde.clone(),policy.clone(),parent.clone());Box::pin(async move {
        // Entirely new personal items, rows and saved conditions precede cold
        // admission; no existing HP or lifecycle timestamp is rewritten.
        let type_id=policy.den_types[0];
        let den_radius=f64::from(sde.types.get(type_id).unwrap().radius.unwrap());
        let parent_radius=f64::from(sde.types.get(infinity_sde::space_components::skyhooks::TYPE_SKYHOOK).unwrap().radius.unwrap());
        let offset=parent_radius+den_radius+100.0;
        let producer_position=[parent.x+offset,parent.y,parent.z];
        let orphan_position=[producer_position[0]+policy.own_group_range_m*2.0+den_radius*2.0,parent.y,parent.z];
        let orphan=items::creation::positioned(tx,type_id,character,system,orphan_position).await?;
        assert!(super::HISTORICAL_ITEM.set(orphan).is_ok());
        let producer=items::creation::positioned(tx,type_id,character,system,producer_position).await?;
        let old_hook:i64=tx.query_one("SELECT nextval('game.items_item_id_seq') AS item",&[]).await?.get("item");
        let at=now-(policy.reinforcement_seconds+policy.jitter_seconds)*FILETIME_SECOND;
        let mut saved=super::calendar::seed(&policy,at);
        saved.item_id=orphan;saved.owner_id=character;saved.skyhook_id=old_hook;saved.planet_id=planet;
        saved.system_id=system;saved.type_id=type_id;saved.orphaned=true;saved.enabled=false;saved.reinforced=true;
        saved.infomorphs=17;saved.evolution_paused_at=Some(at);saved.production_paused_at=Some(at);
        saved.activation_at=at-policy.production_seconds*FILETIME_SECOND*24*365;saved.production_ordinal=24*365;
        saved.reinforced_until=Some(now-1);saved.development=100;saved.anarchy=100;
        saved.anarchy_workforce_percent=policy.stages.last().unwrap().workforce_percent;
        assert!(mercenary_dens::insert(tx,&saved).await?);
        // Zero stock/ordinal are persisted, not a pure-kernel result written
        // back as if gameplay produced it. Recovery must settle the two hours.
        let mut active=super::calendar::seed(&policy,now-policy.production_seconds*FILETIME_SECOND*2);
        active.item_id=producer;active.owner_id=character;active.skyhook_id=parent.item_id;active.planet_id=planet;
        active.system_id=system;active.type_id=type_id;
        assert_eq!((active.infomorphs,active.production_ordinal),(0,0));
        assert!(mercenary_dens::insert(tx,&active).await?);
        let fit=crate::services::fit::Fit::for_space_type(sde,type_id,Vec::new());
        let stats=crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma,infinity_dogma::Key::Ship);
        // Invert the actual SDE recharge curve only to select a legal damaged
        // initial value with 90 seconds before natural half-shield. Runtime
        // recharge and the repair comparison still use the shared helper.
        let tau=(stats.shield_tau_ms/1000.0).max(0.001);let half=0.5_f64.sqrt();
        let root=1.0-(1.0-half)*(450.0/tau).exp();
        assert!(root>0.0&&root<half,"the real den SDE must support the 90-second cold-entry margin");
        let shield=stats.max[0]*root*root;
        let mut written=items::dogma::save_conditions(tx,system,&[ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE],
            &[(orphan,[shield,0.0,0.0],now),(producer,[stats.max[0],0.0,0.0],now)]).await?;
        written.sort_unstable();let mut expected=vec![orphan,producer];expected.sort_unstable();assert_eq!(written,expected);
        Ok::<_,infinity_storage::Error>(Historical {orphan,producer,parent:parent.item_id,system})
    })},|value,()|async {Ok(value)}).await.unwrap();
    assert!(r.world.with(system,|_|()).await.is_none(),"complete saved state must precede the first normal cold load");
    historical
}

/// A complete saved late-siege or offline-reinforced phase, never a live HP edit.
pub(super) async fn siege_phase(f:&Fixture,site:&ColdSite,paused:bool)->i64 {
    let policy=service::production::current().unwrap();
    snapshot(f,site,policy.den_types[0],paused,true).await
}
pub(super) async fn query_phase(f:&Fixture,site:&ColdSite,type_id:i32,paused:bool)->i64 {
    snapshot(f,site,type_id,paused,false).await
}
async fn snapshot(f:&Fixture,site:&ColdSite,type_id:i32,paused:bool,damaged:bool)->i64 {
    use infinity_core::consts::dogma::{ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE};
    let r=resources(f);let policy=service::production::current().unwrap();
    let system=site.parent.system_id;let parent=site.parent.clone();let now=filetime_now();
    assert!(r.world.with(system,|_|()).await.is_none());
    let sde=r.sde.clone();let owner=f.ids.characters[0];
    let item=r.db.transaction(|tx,_:&mut ()| {let (sde,policy,parent)=(sde.clone(),policy.clone(),parent.clone());Box::pin(async move {
        let radius=f64::from(sde.types.get(type_id).unwrap().radius.unwrap());
        let parent_radius=f64::from(sde.types.get(infinity_sde::space_components::skyhooks::TYPE_SKYHOOK).unwrap().radius.unwrap());
        let item=items::creation::positioned(tx,type_id,owner,system,[parent.x+parent_radius+radius+100.0,parent.y,parent.z]).await?;
        let at=if damaged||paused {now-policy.production_seconds*FILETIME_SECOND*2}else{now};
        let mut row=super::calendar::seed(&policy,at);
        row.item_id=item;row.owner_id=owner;row.skyhook_id=parent.item_id;row.planet_id=parent.planet_id;
        row.system_id=system;row.type_id=type_id;row.activation_at=at-policy.activation_seconds*FILETIME_SECOND;
        if damaged||paused {row.development=100;row.anarchy=100;}
        row.anarchy_workforce_percent=if damaged||paused {policy.stages.last().unwrap().workforce_percent}else{policy.stages[0].workforce_percent};
        if paused {
            row.reinforced=true;row.reinforced_until=Some(now+policy.reinforcement_seconds*FILETIME_SECOND);
            row.evolution_paused_at=Some(at);
        }
        assert_eq!((row.production_ordinal,row.infomorphs),(0,0));
        assert!(mercenary_dens::insert(tx,&row).await?);
        let fit=crate::services::fit::Fit::for_space_type(sde,type_id,Vec::new());
        let stats=crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma,infinity_dogma::Key::Ship);
        let shield=if paused {0.0}else if damaged {stats.max[0]*0.05}else{stats.max[0]};
        assert_eq!(items::dogma::save_conditions(tx,system,&[ATTR_SHIELD_CHARGE,ATTR_ARMOR_DAMAGE,ATTR_HULL_DAMAGE],
            &[(item,[shield,0.0,0.0],now)]).await?,vec![item]);
        Ok::<_,infinity_storage::Error>(item)
    })},|value,()|async move {Ok(value)}).await.unwrap();
    assert!(r.world.with(system,|_|()).await.is_none(),"all phase rows and saved conditions precede normal cold load");
    item
}
