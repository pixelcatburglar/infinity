//! Independent complete diagnostic oracle built from frozen authored candidates.
use super::super::{fixture::{Scene,Pilot},capture::{Capture,Step},assertions};
use std::collections::BTreeMap;
use rand::{RngExt,SeedableRng,rngs::StdRng};
use serde_json::{json,Value as Json};
use marshal::Value;
use crate::lua::content::abyssal::model::Candidate;

fn weighted<'a>(candidates:&[&'a Candidate],rng:&mut StdRng)->&'a Candidate {
    let mut draw=rng.random_range(0..candidates.iter().map(|c|c.weight).sum::<i64>());
    for candidate in candidates {if draw<candidate.weight{return candidate}draw-=candidate.weight;}
    panic!("positive frozen weights");
}

fn wire(value:Json)->Value {
    match value {
        Json::Null=>Value::None,Json::Bool(v)=>Value::Bool(v),
        Json::Number(n)=>n.as_i64().map(Value::Int).unwrap_or_else(||Value::Float(n.as_f64().unwrap())),
        Json::String(s)=>Value::str(s),Json::Array(a)=>Value::List(a.into_iter().map(wire).collect()),
        Json::Object(o)=>Value::dict(o.into_iter().map(|(k,v)|(k,wire(v)))),
    }
}

pub(super) async fn run(scene:&Scene,capture:&mut Capture,pilot:&mut Pilot) {
    let d=&scene.content.definitions;
    let tier=0;
    let budget=d.budgets[tier];
    // One bounded report with no controller family keeps the oracle independent
    // of physical placement; the gameplay rooms exercise the full generator.
    let family=d.families.iter().find(|f|f.minimum_tier==0 && f.leaders.iter().any(|c|!c.support&&c.minimum_tier==0&&c.cost<=budget)
        && f.leaders.iter().chain(&f.pool).all(|c|!c.controller)).unwrap();
    let pin=crate::lua::content_policy("abyssal").unwrap();
    let seed=crate::lua::content::abyssal::report::diagnostic_seed(pin.version(),pin.fingerprint(),tier as i64,family.id,1);
    let mut rng=StdRng::seed_from_u64(seed);
    let leaders=family.leaders.iter().filter(|c|!c.support&&c.minimum_tier==0&&c.cost<=budget).collect::<Vec<_>>();
    let first=weighted(&leaders,&mut rng);
    let mut roster=vec![first];
    let mut spent=first.cost;
    let mut supports=0_i64;
    while roster.len()<(d.max_roots as usize) {
        let candidates=family.leaders.iter().chain(&family.pool).filter(|c|c.minimum_tier==0&&c.cost<=budget-spent
            && (!c.support||(supports+1)*d.support_divisor<=roster.len() as i64+d.support_divisor)).collect::<Vec<_>>();
        if candidates.is_empty(){break}
        let selected=weighted(&candidates,&mut rng);
        supports+=i64::from(selected.support);
        spent+=selected.cost;
        roster.push(selected);
    }
    let mut quantities=BTreeMap::<i32,(&Candidate,i64)>::new();
    for candidate in &roster {quantities.entry(candidate.type_id).or_insert((candidate,0)).1+=1;}
    let npcs=quantities.into_values().map(|(c,quantity)|json!({"type_id":c.type_id,"quantity":quantity,
        "behavior_name":c.behavior,"behavior_id":if c.behavior=="support"{1}else{0},"cost":c.cost,
        "total_cost":c.cost*quantity,"npc_tag_names":"","npc_tags":[],"weight":c.weight})).collect::<Vec<_>>();
    let expected=wire(json!({"difficulty_tier":tier,"spawn_table_id":family.id,"average_spawn_points":budget as f64,
        "average_spent_points":spent as f64,"average_remaining_points":(budget-spent) as f64,"average_number_of_npcs":roster.len() as f64,
        "unsupported_tag_names":"","unsupported_tags":[],"spawns":[{"npc_fleet_type_name":family.name,"npc_fleet_type_id":family.id,
        "group_behavior_name":family.name,"group_behavior_id":family.id,"spawn_points":budget,"spent_points":spent,
        "remaining_points":budget-spent,"npc_fleet_spawn_tag_names":"","npc_fleet_spawn_tags":[],"npcs":npcs}]}));
    let assets=assertions::Assets::read(&scene.db,pilot.owner.character).await;
    let args=vec![Value::Int(tier as i64),Value::Int(family.id),Value::Int(1)];
    let runs= infinity_storage::dao::abyssal::runs::active(&scene.db).await.unwrap().len();
    let role=pilot.client.login.role;
    pilot.client.login.role=infinity_core::consts::GM_ROLES;
    capture.call(&mut pilot.client,Step {id:"full-spawn-report".into(),service:"abyssal_content_manager",method:"generate_abyss_npc_spawn_report",
        args:args.clone(),expected,error:false,coverage:vec!["spawn-report"]},json!({"seed":seed,"version":pin.version(),"tier":tier,"family":family,"budget":budget})).await;
    pilot.client.login.role=role;
    capture.call(&mut pilot.client,Step {id:"non-gm-report-refused".into(),service:"abyssal_content_manager",method:"generate_abyss_npc_spawn_report",
        args,expected:Value::tuple([Value::str(infinity_core::messages::MSG_CUSTOM_NOTIFY),Value::dict([("notify",Value::unicode(infinity_core::messages::gm::GM_ROLE_REQUIRED))])]),error:true,coverage:vec!["spawn-report-denied"]},json!({"role":role})).await;
    assert_eq!(assertions::Assets::read(&scene.db,pilot.owner.character).await,assets,"read-only report creates and consumes no items");
    assert_eq!(infinity_storage::dao::abyssal::runs::active(&scene.db).await.unwrap().len(),runs,"report allocates no run or leases");
}
