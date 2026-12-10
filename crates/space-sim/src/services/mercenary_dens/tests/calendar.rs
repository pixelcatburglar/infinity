//! Stable-phase and bounded-offline checks using the shipped compiled policy.
//! These are pure calendar inputs, not edits of a running den or its database.
use super::service;
use infinity_storage::dao::mercenary_dens::Row;
use crate::lua::content::mercenary_dens::Policy;
use infinity_core::{consts::FILETIME_SECOND,time::filetime_now};

pub(super) fn seed(policy:&Policy,at:i64)->Row {
    Row {item_id:1,owner_id:1,skyhook_id:1,planet_id:1,system_id:1,type_id:policy.den_types[0],
        enabled:true,orphaned:false,reinforced:false,patrol_triggered:false,activation_at:at,reinforced_until:None,
        development:0,anarchy:0,anarchy_workforce_percent:policy.stages[0].workforce_percent,
        development_at:at,anarchy_at:at,development_remainder:0,
        anarchy_remainder:0,evolution_paused_at:None,production_at:at,production_remainder:0,
        production_paused_at:None,production_seed:27,production_ordinal:0,infomorphs:0,
        content_version:policy.version.clone(),revision:0}
}
pub(super) fn check(policy:&Policy) {
    let at=filetime_now();
    let hour=policy.production_seconds*FILETIME_SECOND;
    let mut batched=seed(policy,at);let mut frequent=batched.clone();
    // An extraction boundary must not reroll any already completed ordinal.
    service::production::advance(&mut batched,at+hour*11+hour/3,policy).unwrap();
    for ordinal in 1..=11 {service::production::advance(&mut frequent,at+hour*ordinal,policy).unwrap();}
    service::production::advance(&mut frequent,at+hour*11+hour/3,policy).unwrap();
    assert_eq!(batched,frequent);
    batched.infomorphs-=17;frequent.infomorphs-=17;
    service::production::advance(&mut batched,at+hour*12,policy).unwrap();
    service::production::advance(&mut frequent,at+hour*12,policy).unwrap();
    assert_eq!(batched,frequent);assert_eq!(batched.production_remainder,0);
    // Fixed bands expose the shared-time ordering independently of the RNG.
    let mut exact=policy.clone();
    for stage in &mut exact.stages {stage.yield_max=stage.yield_min;}
    let mut boundary=seed(&exact,at);
    boundary.development=15;boundary.anarchy=15;
    let day=exact.evolution_seconds*FILETIME_SECOND*5;
    service::production::advance(&mut boundary,at+day,&exact).unwrap();
    assert_eq!((boundary.development,boundary.anarchy),(20,20));
    let ticks=day/hour;
    assert_eq!(boundary.infomorphs,(ticks-1)*exact.stages[0].yield_min+exact.stages[1].yield_min,
        "evolution settles before the coincident hourly draw");
    let mut paused=seed(policy,at);
    paused.reinforced=true;paused.reinforced_until=Some(at+hour*7);
    paused.evolution_paused_at=Some(at);
    let evolution=policy.evolution_seconds*FILETIME_SECOND;
    paused.development_remainder=evolution/3;paused.anarchy_remainder=evolution/4;
    paused.production_remainder=hour/5;
    service::production::advance(&mut paused,at+hour*6,policy).unwrap();
    assert_eq!((paused.development,paused.anarchy),(0,0));
    assert_eq!(paused.production_ordinal,6);assert!(paused.infomorphs>0);
    assert_eq!((paused.development_remainder,paused.anarchy_remainder),(evolution/3,evolution/4));
    assert_eq!(paused.production_remainder,hour/5);
    service::production::advance(&mut paused,at+hour*7,policy).unwrap();
    assert_eq!(paused.reinforced_until,None);assert_eq!(paused.evolution_paused_at,None);
    service::production::advance(&mut paused,at+hour*7+evolution-evolution/3,policy).unwrap();
    assert_eq!((paused.development,paused.anarchy),(1,0),"reinforcement resumes both independent pre-existing phases");
    let years=hour*24*365*200;
    let mut offline=seed(policy,at);
    let started=std::time::Instant::now();
    service::production::advance(&mut offline,at+years,policy).unwrap();
    assert_eq!(offline.infomorphs,policy.capacity);
    assert_eq!(offline.production_ordinal,years/hour);
    assert_eq!((offline.development,offline.anarchy),(100,100));
    assert!(started.elapsed()<std::time::Duration::from_secs(2),"bounded saturation must not walk 200 years of hours");
    let completed=offline.clone();
    service::production::advance(&mut offline,at+years,policy).unwrap();assert_eq!(offline,completed);
}
