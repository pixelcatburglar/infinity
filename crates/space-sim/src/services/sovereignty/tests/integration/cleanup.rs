//! Explicit offline cleanup of one recorded orbital or workforce Hub fixture.
//! Never discovers identities by name, age, sequence ranges or missing outcome.
use super::fixture::{self,Ids};
use crate::db::Db;
use infinity_storage::dao::{accounts,characters,corporations,alliances,items,skyhooks,access_groups};
use anyhow::{ensure,Context};
use serde::Deserialize;
use std::{collections::BTreeSet,io::Write};

use crate::services::tests::fixture::identity::{self,Database};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {database:Database,ids:Ids,process_id:u32,recorded_at:i64,stage:String}

pub(super) async fn run() {
    crate::tests::init_config();
    let input=std::env::var_os("INFINITY_SKYHOOK_FIXTURE_EVIDENCE").expect("explicit original fixture evidence path");
    let evidence:Evidence=serde_json::from_slice(&std::fs::read(input).expect("read original identity evidence")).expect("complete original identity evidence");
    let output=std::env::var_os("INFINITY_SKYHOOK_CLEANUP_OUTCOME").expect("unique cleanup outcome path");
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(output).expect("create new cleanup outcome without replacing original evidence");
    let result=checked_cleanup(&evidence).await;
    let outcome=serde_json::json!({"stage":"explicit_cleanup_finished","database":{"name":evidence.database.name,"oid":evidence.database.oid,
        "server_address":evidence.database.server_address,"server_port":evidence.database.server_port},"ids":evidence.ids,
        "original_process_id":evidence.process_id,"original_recorded_at":evidence.recorded_at,"cleanup_ok":result.is_ok(),
        "cleanup":result.as_ref().ok(),"error":result.as_ref().err().map(ToString::to_string)});
    file.write_all(&serde_json::to_vec_pretty(&outcome).unwrap()).and_then(|()|file.sync_all()).expect("preserve exact cleanup outcome");
    result.unwrap();
}

async fn checked_cleanup(evidence:&Evidence)->anyhow::Result<serde_json::Value> {
    let workforce=evidence.stage=="before_workforce_fixture_commit";
    ensure!((workforce || evidence.stage=="before_initial_fixture_commit") && evidence.recorded_at>0 && evidence.process_id>0,"unexpected identity evidence stage");
    let ids=evidence.ids;
    ensure!(ids.account>0 && ids.characters.iter().chain(&ids.corps).chain(&ids.alliances).chain(&ids.systems).all(|id|*id>0),"incomplete fixture identity");
    ensure!(ids.characters.into_iter().collect::<BTreeSet<_>>().len()==3 && ids.corps.into_iter().collect::<BTreeSet<_>>().len()==3
        && ids.alliances[0]!=ids.alliances[1] && ids.systems[0]!=ids.systems[1],"overlapping recorded identities");
    let network:Vec<_>=ids.network_systems.into_iter().filter(|id|*id!=0).collect();
    ensure!(if workforce {network.len()>=6 && network.iter().all(|id|*id>0) && network.iter().copied().collect::<BTreeSet<_>>().len()==network.len()} else {network.is_empty()},"network scope does not match the original fixture stage");
    let scope:BTreeSet<_>=ids.systems.into_iter().chain(network.iter().copied()).collect();
    let db=Db::connect(&crate::tests::database::test_database()).await?;
    let actual=identity::database(&db).await?;
    ensure!(actual.name==evidence.database.name && actual.oid==evidence.database.oid
        && actual.server_address==evidence.database.server_address && actual.server_port==evidence.database.server_port,"database identity differs from original fixture evidence");
    // This is an exact recorded-key lookup, not a name-based candidate search.
    let account=accounts::authentication::find(&db,&format!("hub-fixture-{}",ids.characters[0])).await?;
    if let Some(account)=account {
        ensure!(account.user_id==ids.account && account.role==infinity_core::consts::GM_ROLES,"recorded account ownership differs");
    } else {
        ensure!(accounts::authentication::role(&db,ids.account).await?.is_none(),"recorded account ID belongs to another identity");
    }
    let names=characters::persistence::names(&db,ids.account).await?;
    ensure!(names.iter().all(|row|ids.characters.contains(&row.character_id)),"unrecorded character under fixture account");
    for index in 0..3 {
        let character=ids.characters[index];
        if let Some(user)=characters::persistence::user_for_character(&db,character).await? {
            ensure!(user==ids.account,"recorded character belongs to another account");
            ensure!(corporations::registry::character_corp(&db,character).await?==Some(ids.corps[index]),"recorded character corporation differs");
        }
        if let Some(corp)=corporations::registry::corporation(&db,ids.corps[index]).await? {
            ensure!(corp.creator_id==character && corp.ceo_id==Some(character),"recorded corporation has another creator or CEO");
            ensure!(corp.alliance_id.is_none_or(|id|ids.alliances.contains(&id)),"recorded corporation joined an unrelated alliance");
            ensure!(alliances::pilots(&db,None,Some(ids.corps[index])).await?.iter().all(|id|ids.characters.contains(id)),"unrecorded corporation member");
        }
    }
    for (index,&alliance) in ids.alliances.iter().enumerate() {
        if let Some(row)=alliances::alliance(&db,alliance).await? {
            let founder=if index==0 {0}else{2};
            ensure!(row.creator_corp==ids.corps[founder] && row.creator_char==ids.characters[founder]
                && row.executor.is_none_or(|id|ids.corps.contains(&id)),"recorded alliance ownership differs");
            ensure!(alliances::members(&db,alliance).await?.iter().all(|member|ids.corps.contains(&member.corporation)),"unrecorded alliance member");
        }
    }
    for (&system,present) in ids.systems.iter().zip(ids.development_present).chain(ids.network_systems.iter().zip(ids.network_development_present)).filter(|(system,_)|**system!=0) {
        if present {
            ensure!(crate::dao::sovereignty::development::read(&db,system).await?.is_some(),"recorded pre-existing development row disappeared");
        }
        let hubs=infinity_storage::dao::sovereignty::structures::snapshots(&db,Some(system),None).await?;
        if workforce && network.contains(&system) {
            let history=db.query("SELECT hub_item_id,old_corporation_id,new_corporation_id,old_alliance_id,new_alliance_id,actor_id,operation_key FROM game.sov_history WHERE system_id=$1 ORDER BY history_id",&[&system]).await?;
            let origin=history.first().map(|row|row.get::<_,i64>("hub_item_id"));
            for row in &history {
                ensure!(Some(row.get::<_,i64>("hub_item_id"))==origin
                    && ["old_corporation_id","new_corporation_id"].iter().all(|column|row.get::<_,Option<i64>>(*column).is_none_or(|id|ids.corps.contains(&id)))
                    && ["old_alliance_id","new_alliance_id"].iter().all(|column|row.get::<_,Option<i64>>(*column).is_none_or(|id|ids.alliances.contains(&id)))
                    && row.get::<_,Option<i64>>("actor_id").is_none_or(|id|ids.characters.contains(&id)),"network system contains unrelated Hub history");
            }
            if let Some(first)=history.first() {
                ensure!(first.get::<_,String>("operation_key")==format!("fixture-claim:{}",origin.unwrap())
                    && first.get::<_,Option<i64>>("old_corporation_id").is_none()
                    && first.get::<_,Option<i64>>("new_corporation_id")==Some(ids.corps[0])
                    && first.get::<_,Option<i64>>("new_alliance_id")==Some(ids.alliances[0])
                    && first.get::<_,Option<i64>>("actor_id")==Some(ids.characters[0]),"Hub was not created by this recorded workforce scene");
            }
            ensure!(hubs.len()<=1 && hubs.iter().all(|hub|Some(hub.structure.item_id)==origin && hub.structure.source_item_id==hub.structure.item_id
                && hub.structure.deployer_character_id==ids.characters[0] && hub.structure.deployer_corporation_id==ids.corps[0]
                && hub.system.claim_corporation_id.is_none_or(|id|ids.corps.contains(&id))
                && hub.system.alliance_id.is_none_or(|id|ids.alliances.contains(&id))),"network system contains an unrecorded Hub");
        } else {
            ensure!(hubs.is_empty(),"runtime-only fixture unexpectedly contains a Hub; stop rather than clear another scenario");
            if let Some(row)=infinity_storage::dao::sovereignty::systems::read(&db,system).await? {
                ensure!(row.hub_item_id.is_none() && row.claim_corporation_id.is_none(),"runtime-only fixture unexpectedly has a sovereignty claim");
            }
            ensure!(db.query("SELECT hub_item_id FROM game.sov_history WHERE system_id=$1",&[&system]).await?.is_empty(),"runtime-only fixture unexpectedly has Hub history");
        }
    }
    let parents=skyhooks::list(&db,None,None).await?;
    let mut groups=BTreeSet::new();
    for row in &parents {
        if ids.corps.contains(&row.corporation_id) {
            ensure!(scope.contains(&row.system_id),"fixture skyhook moved outside recorded systems");
            let settings=skyhooks::settings::read(&db,row.item_id).await?.context("fixture skyhook settings missing")?;
            ensure!(settings.take_acl==row.take_acl,"row/settings ACL identity differs");
            groups.extend(row.take_acl);
        } else {
            ensure!(!scope.contains(&row.system_id),"unrelated skyhook in the cleanup system scope");
        }
    }
    for &group in &groups {
        let row=access_groups::group(&db,group).await?.context("referenced ACL group missing")?;
        ensure!(ids.characters.contains(&row.creator_id),"ACL creator is not this recorded fixture");
        ensure!(access_groups::members(&db,group).await?.iter().all(|member|ids.characters.contains(&member.member_id)),"ACL is shared with an unrecorded identity");
        for parent in &parents {
            if !ids.corps.contains(&parent.corporation_id) {
                let settings=skyhooks::settings::read(&db,parent.item_id).await?;
                ensure!(parent.take_acl!=Some(group) && settings.is_none_or(|settings|settings.take_acl!=Some(group)),"ACL is shared by another skyhook");
            }
        }
        let referenced:bool=db.query_one("SELECT EXISTS(SELECT 1 FROM game.bookmark_folders WHERE admin_group_id=$1 OR manage_group_id=$1 OR use_group_id=$1 OR view_group_id=$1) AS referenced",&[&group]).await?.get("referenced");
        ensure!(!referenced,"ACL is also used by bookmark custody");
    }
    let owners:Vec<_>=ids.corps.into_iter().chain(ids.characters).collect();
    let mut owned=Vec::new();
    let allocated:Vec<_>=ids.ships.into_iter().chain(ids.modules).chain(ids.fuel).chain(ids.sources).chain([ids.cloak,ids.assistance]).collect();
    ensure!(allocated.iter().all(|id|*id>0) && allocated.iter().copied().collect::<BTreeSet<_>>().len()==allocated.len(),"invalid allocated item identities");
    ensure!(items::loading::load_items(&db,items::loading::ItemQuery::Ids(&allocated)).await?.iter().all(|item|owners.contains(&item.owner_id)),"an explicitly recorded item now belongs to another owner");
    for &owner in &owners {
        owned.extend(items::loading::load_items(&db,items::loading::ItemQuery::Owner(owner)).await?.into_iter().map(|item|item.item_id));
    }
    let debris=items::persistent_debris::by_roots(&db,&owned).await?;
    for meta in debris.values() {
        ensure!(meta.killmail_id.is_none(),"runtime-only fixture unexpectedly has a kill report; exact report cleanup needs separate authorization");
        ensure!(items::loading::load_items(&db,items::loading::ItemQuery::Location(meta.root)).await?.iter().all(|item|owners.contains(&item.owner_id)),"debris contains unrecorded player assets");
    }
    let groups:Vec<_>=groups.into_iter().collect();
    // All checks precede mutations. The main agent separately excludes live writers.
    let group_cleanup=fixture::cleanup_access_groups(&groups).await;
    tokio::spawn(async move {fixture::cleanup(ids).await}).await.context("original fixture cleanup panicked")?;
    group_cleanup?;
    for &owner in &owners {
        ensure!(items::loading::load_items(&db,items::loading::ItemQuery::Owner(owner)).await?.is_empty(),"fixture items remain");
    }
    for &character in &ids.characters {ensure!(characters::persistence::user_for_character(&db,character).await?.is_none(),"fixture character remains");}
    for &corp in &ids.corps {ensure!(corporations::registry::corporation(&db,corp).await?.is_none(),"fixture corporation remains");}
    for &group in &groups {ensure!(access_groups::group(&db,group).await?.is_none(),"fixture ACL remains");}
    ensure!(accounts::authentication::role(&db,ids.account).await?.is_none(),"fixture account remains");
    for &alliance in &ids.alliances {ensure!(alliances::alliance(&db,alliance).await?.is_none(),"fixture alliance remains");}
    for (&system,present) in ids.systems.iter().zip(ids.development_present).chain(ids.network_systems.iter().zip(ids.network_development_present)).filter(|(system,_)|**system!=0) {
        ensure!(crate::dao::sovereignty::development::read(&db,system).await?.is_some()==present,"development before-image presence was not restored");
    }
    for meta in debris.values() {
        ensure!(items::persistent_debris::get(&db,meta.root).await?.is_none(),"fixture debris lifecycle remains");
        ensure!(infinity_storage::dao::jobs::lock_job(&db,&crate::services::inventory::persistent_debris::job_id(meta.root)).await?.is_none(),"fixture debris expiry job remains");
    }
    Ok(serde_json::json!({"access_groups":groups,"debris_roots":debris.keys().collect::<Vec<_>>(),"owned_items":owned.len()}))
}
