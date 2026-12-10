//! Industry filtering and inherited conversion outputs through real requests.
//! Short jobs use unchanged SDE durations; no scheduler deadlines are rewritten.
use super::*;
use infinity_sde::industry::MANUFACTURING;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; target under four minutes"]
async fn industry_preference_and_conversion_outputs_retain_binding() {
    let mut f = Station::new().await;
    let owner = f.actor.character;
    let plain = Value::Dict(vec![]);
    let station = f.client.sde.map.station(f.station).unwrap();
    assert!(infinity_economy::industry::Facility::from_station(&f.client.sde,station).unwrap().activities().contains(&MANUFACTURING));
    let (bp_type,materials,product,per_run) = f.client.sde.types.iter().filter(|ty| ty.published==Some(true)).filter_map(|ty| {
        let activity = f.client.sde.industry.activity(ty.type_id,MANUFACTURING)?;
        (activity.time>0.0 && activity.time<=120.0 && !activity.materials.is_empty() && activity.materials.iter().all(|(_,q)| *q>0) && activity.products.len()==1 && activity.products[0].1>0).then(|| (ty.type_id,activity))
    }).min_by(|(_,a),(_,b)| a.time.total_cmp(&b.time)).map(|(ty,a)| (ty,a.materials.clone(),a.products[0].0,a.products[0].1)).expect("published fast manufacturing recipe, unchanged SDE time at most 120s");
    let activity = f.client.sde.industry.activity(bp_type,MANUFACTURING).unwrap();
    for &(skill,level) in &activity.skills {
        infinity_storage::dao::skills::training::set_level(&f.db,owner,skill,level,0).await.unwrap();
    }
    let blueprint = f.stack(bp_type,1).await;
    f.db.execute("UPDATE game.items SET singleton=true WHERE item_id=$1",&[&blueprint]).await.unwrap();
    let mut input_ids = Vec::new();
    for &(kind,count) in &materials { let id=f.stack(kind,count).await; bind(&mut f.client,id).await; input_ids.push(id); }
    let location = Value::dict([("itemID",Value::Int(f.station)),("flagID",Value::Int(i64::from(FLAG_HANGAR))),("ownerID",Value::Int(owner))]);
    let request = Value::dict([("blueprintID",Value::Int(blueprint)),("facilityID",Value::Int(f.station)),("activityID",Value::Int(i64::from(MANUFACTURING))),("runs",Value::Int(1)),("licensedRuns",Value::Int(1)),("inputLocation",location.clone()),("outputLocation",location.clone())]);
    let preview = rpc(&mut f.client,"industryMonitor","ConnectJob",&[request.clone()],&plain,None).await.unwrap();
    let Value::Dict(available) = &preview.items().unwrap()[1] else { panic!("availability dictionary") };
    for &(kind,_) in &materials { assert_eq!(available.iter().find(|(key,_)| key.as_int()==Some(i64::from(kind))).and_then(|(_,v)| v.as_int()).unwrap_or(0),0); }
    refused(rpc(&mut f.client,"industryManager","InstallJob",&[request.clone()],&plain,None).await);
    for (&id,&(_,amount)) in input_ids.iter().zip(&materials) { assert_eq!(quantity(&f.db,id).await,amount); }
    rpc(&mut f.client,"soulBound","SetIndustryJobSoulBoundFilterState",&[Value::Bool(true)],&plain,None).await.unwrap();
    let preview = rpc(&mut f.client,"industryMonitor","ConnectJob",&[request.clone()],&plain,None).await.unwrap();
    let Value::Dict(available) = &preview.items().unwrap()[1] else { panic!("availability dictionary") };
    for &(kind,amount) in &materials { assert_eq!(available.iter().find(|(key,_)| key.as_int()==Some(i64::from(kind))).and_then(|(_,v)| v.as_int()),Some(amount)); }
    let job_id = rpc(&mut f.client,"industryManager","InstallJob",&[request.clone()],&plain,None).await.unwrap().as_int().unwrap();
    let job = infinity_storage::dao::industry::job(&f.db,job_id).await.unwrap().unwrap();
    assert_eq!(job.soul_bound_owner,Some(owner));
    for id in input_ids { assert_eq!(quantity(&f.db,id).await,0); }
    let remaining = (job.end-infinity_core::time::filetime_now()).max(0);
    assert!(remaining<=120*infinity_core::consts::FILETIME_SECOND,"fixture job exceeds scene budget");
    tokio::time::sleep(std::time::Duration::from_millis(u64::try_from(infinity_core::time::ms_from_filetime_ticks(remaining)).unwrap()+10)).await;
    assert_eq!(rpc(&mut f.client,"industryManager","CompleteJob",&[Value::Int(job_id),Value::Int(job.system)],&plain,None).await.unwrap(),Value::None);
    let made = f.db.query("SELECT i.item_id,i.quantity,b.bound_owner_id FROM game.items i LEFT JOIN game.item_soul_bindings b USING(item_id) WHERE i.owner_id=$1 AND i.type_id=$2",&[&owner,&product]).await.unwrap();
    assert_eq!(made.iter().map(|r| r.get::<_,i64>("quantity")).sum::<i64>(),per_run);
    assert!(made.iter().all(|r| r.get::<_,Option<i64>>("bound_owner_id")==Some(owner)));
    // A blueprint alone is sufficient to capture output ownership; this
    // second real job is cancelled normally, without another timer wait.
    bind(&mut f.client,blueprint).await;
    for &(kind,count) in &materials { f.stack(kind,count).await; }
    let blueprint_job=rpc(&mut f.client,"industryManager","InstallJob",&[request],&plain,None).await.unwrap().as_int().unwrap();
    assert_eq!(infinity_storage::dao::industry::job(&f.db,blueprint_job).await.unwrap().unwrap().soul_bound_owner,Some(owner));
    rpc(&mut f.client,"industryManager","CancelJob",&[Value::Int(blueprint_job),Value::Int(job.system)],&plain,None).await.unwrap();
    assert_eq!(binding(&f.db,blueprint).await,Some(owner));
    // Ordinary and bound input portions must yield separate, correctly bound
    // stacks even when both conversions produce the same material type.
    let source_type = f.client.sde.types.iter().find(|ty| ty.published==Some(true) && ty.materials().iter().any(|m| m.quantity.is_some_and(|q| q>=100)) && ty.materials().iter().all(|m| m.material_type_id!=product) && ty.portion_size.is_some_and(|n| n>0)).unwrap().type_id;
    let portion = i64::from(f.client.sde.types.get(source_type).unwrap().portion_size.unwrap());
    let bound_source=f.stack(source_type,portion).await;
    let ordinary_source=f.stack(source_type,portion).await;
    bind(&mut f.client,bound_source).await;
    let outputs_before = f.db.query("SELECT item_id FROM game.items WHERE owner_id=$1",&[&owner]).await.unwrap().into_iter().map(|r| r.get::<_,i64>("item_id")).collect::<Vec<_>>();
    let source_ids=Value::list([Value::Int(bound_source),Value::Int(ordinary_source)]);
    rpc(&mut f.client,"reprocessingSvc","Reprocess",&[source_ids,Value::Int(f.station),Value::Int(owner),Value::Int(f.station),Value::Int(i64::from(FLAG_HANGAR))],&plain,Some(&Value::tuple([Value::Int(f.station)]))).await.unwrap();
    assert_eq!((quantity(&f.db,bound_source).await,quantity(&f.db,ordinary_source).await),(0,0));
    let outputs=f.db.query("SELECT i.type_id,i.quantity,b.bound_owner_id FROM game.items i LEFT JOIN game.item_soul_bindings b USING(item_id) WHERE owner_id=$1 AND NOT (i.item_id=ANY($2))",&[&owner,&outputs_before]).await.unwrap();
    assert!(!outputs.is_empty());
    let mut totals=std::collections::BTreeMap::<i32,(i64,i64)>::new();
    for row in outputs { let q=row.get::<_,i64>("quantity"); let entry=totals.entry(row.get("type_id")).or_default(); match row.get::<_,Option<i64>>("bound_owner_id") {Some(id)=>{assert_eq!(id,owner);entry.0+=q},None=>entry.1+=q} }
    assert!(totals.values().all(|&(bound,ordinary)| bound>0 && bound==ordinary));
    let (crate_type,rewards)=f.client.sde.crates.iter().find_map(|d| d.preview(false,None).ok().filter(|v| !v.is_empty()).map(|v| (d.type_id,v))).unwrap();
    let source=f.stack(crate_type,1).await;
    bind(&mut f.client,source).await;
    let rewards=rpc(&mut f.client,"crateService","OpenCrate",&[Value::Int(source)],&plain,None).await.unwrap().items().unwrap().to_vec().into_iter().zip(rewards).collect::<Vec<_>>();
    assert!(!rewards.is_empty());
    for (row,(kind,count)) in rewards { let fields=row.items().unwrap(); let id=fields[0].as_int().unwrap(); assert_eq!(fields[1].as_int(),Some(i64::from(kind))); assert_eq!(fields[2].as_int(),Some(count)); assert_eq!(binding(&f.db,id).await,Some(owner)); }
    compression(&f.db,&f.client.sde).await;
    f.cleanup().await;
}

async fn compression(db: &Db,sde: &std::sync::Arc<infinity_sde::Sde>) {
    use infinity_core::consts::{FLAG_CARGO,dogma::{ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST,ATTR_ACTIVATION_REQUIRES_ACTIVE_INDUSTRIAL_CORE,ATTR_CONSUMPTION_TYPE,ATTR_CONSUMPTION_QUANTITY,EFFECT_INDUSTRIAL_CORE,EFFECT_INDUSTRIAL_ITEM_COMPRESSION}};
    use crate::services::effects::tests::fixture as effects;
    let compressor=sde.types.iter().find(|t| t.published==Some(true) && t.effects().iter().any(|e| e.effect_id==EFFECT_INDUSTRIAL_ITEM_COMPRESSION) && t.attribute(ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST).is_some_and(|n| n>0.0)).unwrap();
    let list=compressor.attribute(ATTR_COMPRESSIBLE_ITEMS_TYPE_LIST).unwrap() as i64;
    let (source_type,output)=sde.types.iter().find_map(|t| sde.compression.get(t.type_id).filter(|_| sde.typelists.contains(list,t.type_id,t.group_id,t.category_id)).map(|out| (t.type_id,out))).unwrap();
    let core_needed=compressor.attribute(ATTR_ACTIVATION_REQUIRES_ACTIVE_INDUSTRIAL_CORE).unwrap_or(0.0)>0.0;
    let primary=if core_needed { sde.types.iter().find(|t| t.published==Some(true) && t.effects().iter().any(|e| e.effect_id==EFFECT_INDUSTRIAL_CORE)).unwrap() } else { compressor };
    let primary_effect=if core_needed { EFFECT_INDUSTRIAL_CORE } else { EFFECT_INDUSTRIAL_ITEM_COMPRESSION };
    let duration=sde.dogma.effect(primary_effect).unwrap().duration_attribute_id.unwrap();
    let original_duration=primary.attribute(duration).unwrap();
    let mut extra=Vec::new();
    if core_needed {
        let flag=crate::services::effects::fitting::rack(&sde.types,compressor.type_id).unwrap().2+1;
        extra.push(fixture::ShipItemSpec {type_id:compressor.type_id,flag_id:flag,quantity:1,singleton:true,online:true,attributes:&[]});
        extra.push(fixture::ShipItemSpec {type_id:primary.attribute(ATTR_CONSUMPTION_TYPE).unwrap() as i32,flag_id:FLAG_CARGO,quantity:primary.attribute(ATTR_CONSUMPTION_QUANTITY).unwrap().ceil() as i64*2,singleton:false,online:false,attributes:&[]});
    }
    let mut space=effects::in_space(db,sde,primary.type_id,primary_effect,&[(duration,original_duration)],&extra,None,None).await;
    let compressor_id=if core_needed {space.fixture.items[1]} else {space.module};
    let plain=Value::Dict(vec![]);
    let name=effects::effect_name(sde,primary_effect);
    rpc(&mut space.client,"dogmaIM","Activate",&[Value::Int(space.module),Value::str(&name),Value::None,Value::Int(1)],&plain,None).await.unwrap();
    if core_needed {
        assert!(space.client.world.after(space.system,1000).await);
        let name=effects::effect_name(sde,EFFECT_INDUSTRIAL_ITEM_COMPRESSION);
        rpc(&mut space.client,"dogmaIM","Activate",&[Value::Int(compressor_id),Value::str(&name),Value::None,Value::Int(1)],&plain,None).await.unwrap();
    }
    let owner=space.fixture.character;
    let ship=space.fixture.ship;
    let bound=transfers::insert(db,source_type,owner,ship,FLAG_CARGO,2).await.unwrap();
    let ordinary=transfers::insert(db,output,owner,ship,FLAG_CARGO,1).await.unwrap();
    // GM binding uses the inventory moniker of the current ship.
    space.client.login.role=ROLE_GML;
    bind(&mut space.client,bound).await;
    let result=rpc(&mut space.client,"inSpaceCompressionMgr","CompressItemInSpace",&[Value::Int(bound),Value::Int(ship)],&plain,None).await.unwrap();
    let made=result.items().unwrap()[3].as_int().unwrap();
    assert_ne!(made,ordinary);
    assert_eq!((binding(db,made).await,quantity(db,made).await),(Some(owner),2));
    assert_eq!((binding(db,ordinary).await,quantity(db,ordinary).await),(None,1));
    effects::teardown(db,space).await;
}
