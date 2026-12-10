//! Appearance permission lifecycle, real root writes and durable training bases.
//! Mirrors ccSvc.py, paperdoll/common/state.py and character selection against
//! game.characters/character_respec/store_purchases. Authored fixtures cover old
//! null bases and chosen bases; no store purchase or client defect is simulated.
use super::{capture::{Capture,Step,Recipient,notification,session},cleanup,selected};
use crate::services::tests::fixture;
use infinity_core::{consts::{GM_ROLES,TYPE_CHARACTER,FILETIME_SECOND,FILETIME_UNIX_EPOCH,FAR_FUTURE,FALLBACK_ROOKIE_SHIP},messages::{self,character_profile as text}};
use infinity_service::{call::{notify_error,user_error},values::{keyval,row}};
use infinity_storage::dao::characters::{attributes,recustomization as dao};
use marshal::Value;
use serde_json::json;

fn owner_row(character:i64,name:&str,gender:i64)->Value {
    row(Value::list(["ownerID","ownerName","typeID","gender","ownerNameID"].map(Value::str)),vec![Value::Int(character),Value::unicode(name),Value::Int(TYPE_CHARACTER as i64),Value::Int(gender),Value::None])
}
async fn purchase_count(db:&crate::db::Db,account:i64)->i64 {
    db.query_one("SELECT count(*) AS count FROM game.store_purchases WHERE user_id=$1",&[&account]).await.unwrap().get("count")
}
async fn selection(c:&crate::client::Client,state:i64,gender:i64,bloodline:i64)->Value {
    let created=infinity_storage::dao::accounts::selection::creation_date(&c.db,c.login.user_id,FILETIME_SECOND,FILETIME_UNIX_EPOCH).await.unwrap();
    let rows=infinity_storage::dao::characters::selection::characters(&c.db,c.login.user_id,FILETIME_SECOND,FILETIME_UNIX_EPOCH).await.unwrap();
    assert_eq!(rows.len(),1); let r=&rows[0];
    let character=keyval([
        ("characterID",Value::Int(r.character_id)),("characterName",Value::unicode(&r.name)),("corporationID",Value::Int(1)),
        ("allianceID",Value::None),("factionID",Value::None),("stationID",Value::None),
        ("solarSystemID",r.solar_system_id.map(Value::Int).unwrap_or(Value::None)),("structureID",Value::None),
        ("balance",Value::Float(r.balance)),("skillPoints",Value::Int(r.skill_points)),("logoffDate",Value::Int(r.logoff_date)),
        ("deletePrepareDateTime",Value::None),("genderID",Value::Int(gender)),("bloodlineID",Value::Int(bloodline)),("raceID",Value::Int(1)),
        ("shipTypeID",Value::Int(FALLBACK_ROOKIE_SHIP as i64)),("gender",Value::Int(gender)),("balanceChange",Value::Float(0.0)),
        ("paperdollState",Value::Int(state)),("skillTypeID",Value::None),("toLevel",Value::None),
        ("trainingStartTime",Value::None),("trainingEndTime",Value::None),("queueEndTime",Value::None),("finishSP",Value::None),
        ("trainedSP",Value::None),("finishedSkills",Value::list([])),("unreadMailCount",Value::Int(0)),
        ("unprocessedNotifications",Value::Int(0)),("lockTypeID",Value::None),
    ]);
    Value::tuple([Value::list([keyval([
        ("characterSlots",Value::Int(infinity_config::game().accounts.character_slots)),
        ("maxCharacterSlots",Value::Int(infinity_config::game().accounts.character_slots)),
        ("userName",Value::unicode(&c.login.user_name)),("creationDate",Value::Int(created)),("subscriptionEndTime",Value::Int(FAR_FUTURE)),
    ])]),Value::tuple([Value::None,Value::None]),Value::list([character]),Value::list([])])
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn recustomization_lifecycle() {
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner=fixture::create(&db).await.unwrap(); let chosen=fixture::create(&db).await.unwrap();
    let foreign=fixture::create(&db).await.unwrap(); let deleted=fixture::create(&db).await.unwrap(); let gm=fixture::create(&db).await.unwrap();
    let initial=fixture::create(&db).await.unwrap(); let forced=fixture::create(&db).await.unwrap();
    assert!(dao::grant(&db,initial.character,2).await.unwrap());
    assert!(dao::grant(&db,forced.character,4).await.unwrap());
    db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1",&[&deleted.character]).await.unwrap();
    let (mut c,_peer)=selected(&db,owner).await;
    c.session.apply(vec![("genderID",Value::Int(1)),("bloodlineID",Value::Int(1)),("corpid",Value::Int(1))]);
    let (mut admin,_admin_peer)=selected(&db,gm).await; admin.login.role=GM_ROLES; admin.world=c.world.clone(); admin.chat=c.chat.clone();
    let (mut prechosen,_chosen_peer)=selected(&db,chosen).await; prechosen.session.apply(vec![("genderID",Value::Int(1)),("bloodlineID",Value::Int(1))]);
    let (mut account,_account_peer)=selected(&db,owner).await; account.login.user_id=foreign.account;
    let (mut gone,_gone_peer)=selected(&db,deleted).await;
    let (mut before_selection,_selection_peer)=selected(&db,owner).await; before_selection.session.apply(vec![("charid",Value::None)]);
    let (mut initial_editor,_initial_peer)=selected(&db,initial).await;
    let (mut forced_editor,_forced_peer)=selected(&db,forced).await;
    for client in [&mut initial_editor,&mut forced_editor] {client.session.apply(vec![("genderID",Value::Int(1)),("bloodlineID",Value::Int(1))]);}
    let same_race=(1..1000).filter_map(|id|c.sde.characters.bloodline(id)).find(|b|b.bloodline_id!=1 && b.race_id==Some(1)).expect("alternate race-one bloodline").bloodline_id;
    let wrong_race=(1..1000).filter_map(|id|c.sde.characters.bloodline(id)).find(|b|b.race_id.is_some_and(|r|r!=1)).expect("other race bloodline").bloodline_id;
    let old=c.sde.characters.bloodline(1).unwrap();
    // Independent documented starting formula, evaluated from OLD SDE bloodline.
    let expected_bases:Vec<i32>=[old.charisma,old.intelligence,old.memory,old.perception,old.willpower].map(|v|v.unwrap_or(5)+17).into();
    attributes::initialize_respec(&db,owner.character,3).await.unwrap();
    db.execute("UPDATE game.character_respec SET last_respec_date=$2,next_timed_respec=$3 WHERE character_id=$1",&[&owner.character,&123_i64,&456_i64]).await.unwrap();
    let prior=attributes::initialize_respec(&db,chosen.character,4).await.unwrap();
    assert!(attributes::save_respec(&db,chosen.character,&[20,21,22,23,24],&prior,4,789,987).await.unwrap());
    // A fixture permission is ordinary authored initial state, not corruption.
    assert!(dao::grant(&db,chosen.character,3).await.unwrap());
    let before_purchases=purchase_count(&db,owner.account).await;
    let original=Value::dict([("sculpts",Value::list([Value::Float(0.25)])),("clothes",Value::unicode("original"))]);
    let full=Value::dict([("sculpts",Value::list([Value::Float(0.5)])),("clothes",Value::unicode("full"))]);
    let limited=Value::dict([("sculpts",Value::list([])),("clothes",Value::unicode("limited"))]);
    let merged=Value::dict([("sculpts",Value::list([Value::Float(0.5)])),("clothes",Value::unicode("limited"))]);
    let portrait=Value::dict([("pose",Value::Int(1))]);
    assert_eq!(infinity_storage::dao::characters::social::store_doll(&db,owner.character,owner.account,&marshal::dumps(&original),&marshal::dumps(&portrait)).await.unwrap(),1);
    let name:String=db.query_one("SELECT name FROM game.characters WHERE character_id=$1",&[&owner.character]).await.unwrap().get("name");
    let mut recipients=[Recipient::register(&c,owner.character,session(&c))];
    c.world.set_online_session(owner.character,infinity_core::session::OnlineSession::from_session(&c.session));
    let args=|id,appearance:Value|vec![Value::Int(id),appearance,portrait.clone(),Value::Bool(true)];
    let mut steps=vec![
        (0,Step::ok(&c,"state-zero","charMgr","GetPaperdollState",vec![],Value::Int(0))),
        (0,Step::refuse(&c,"gender-no-grant","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(owner.character),Value::Int(0)],notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (0,Step::refuse(&c,"full-no-grant","paperDollServer","UpdateExistingCharacterFull",args(owner.character,full.clone()),notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (1,Step::ok(&admin,"grant-sculpt","slash","SlashCmd",vec![Value::unicode(format!("/grantrecustomize {} 1",owner.character))],Value::unicode(messages::gm::character_profile::gm_grant_recustomize(owner.character,1)))),
        (0,Step::ok(&c,"state-one","charMgr","GetPaperdollState",vec![Value::Int(owner.character)],Value::Int(1))),
        (0,Step::ok(&c,"limited-grant-retained","paperDollServer","UpdateExistingCharacterLimited",args(owner.character,limited.clone()),Value::None)),
        (0,Step::ok(&c,"limited-state-retained","charMgr","GetPaperdollState",vec![],Value::Int(1))),
        (0,Step::refuse(&c,"full-existing-required","paperDollServer","UpdateExistingCharacterFull",vec![Value::Int(owner.character),full.clone(),portrait.clone(),Value::Bool(false)],notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (5,Step::ok(&before_selection,"selection-state-one","charUnboundMgr","GetCharacterSelectionData",vec![],selection(&before_selection,1,1,1).await)),
        (3,Step::refuse(&account,"account-gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(owner.character),Value::Int(0)],user_error(messages::MSG_CHARACTER_NOT_FOUND,vec![]))),
        (0,Step::refuse(&c,"selected-match","charUnboundMgr","UpdateCharacterBloodline",vec![Value::Int(foreign.character),Value::Int(1)],user_error(messages::MSG_CHARACTER_NOT_FOUND,vec![]))),
        (4,Step::refuse(&gone,"deleted-gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(deleted.character),Value::Int(0)],user_error(messages::MSG_CHARACTER_NOT_FOUND,vec![]))),
        (0,Step::refuse(&c,"invalid-gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(owner.character),Value::Int(2)],notify_error(text::RECUSTOMIZATION_INVALID))),
        (0,Step::ok(&c,"gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(owner.character),Value::Int(0)],Value::None)),
        (0,Step::refuse(&c,"sculpt-not-bloodline-grant","charUnboundMgr","UpdateCharacterBloodline",vec![Value::Int(owner.character),Value::Int(same_race)],notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (0,Step::ok(&c,"full-store","paperDollServer","UpdateExistingCharacterFull",args(owner.character,full.clone()),Value::None)),
        (0,Step::ok(&c,"state-consumed","charMgr","GetPaperdollState",vec![],Value::Int(0))),
        (0,Step::refuse(&c,"full-repeat","paperDollServer","UpdateExistingCharacterFull",args(owner.character,full.clone()),notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (0,Step::ok(&c,"limited-store","paperDollServer","UpdateExistingCharacterLimited",args(owner.character,limited),Value::None)),
        (0,Step::ok(&c,"limited-retains-sculpts","paperDollServer","GetPaperDollData",vec![Value::Int(owner.character)],merged)),
        (0,Step::ok(&c,"portrait","paperDollServer","GetPaperDollPortraitDataFor",vec![Value::Int(owner.character)],Value::tuple([Value::list([portrait.clone()]),Value::None]))),
        (1,Step::ok(&admin,"grant-bloodline","slash","SlashCmd",vec![Value::unicode(format!("/grantrecustomize {} 3",owner.character))],Value::unicode(messages::gm::character_profile::gm_grant_recustomize(owner.character,3)))),
        (0,Step::refuse(&c,"legacy-no-gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(owner.character),Value::Int(1)],notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (0,Step::refuse(&c,"bloodline-race","charUnboundMgr","UpdateCharacterBloodline",vec![Value::Int(owner.character),Value::Int(wrong_race)],notify_error(text::RECUSTOMIZATION_INVALID))),
        (0,Step::ok(&c,"bloodline","charUnboundMgr","UpdateCharacterBloodline",vec![Value::Int(owner.character),Value::Int(same_race)],Value::None)),
        (0,Step::ok(&c,"legacy-consumed","charMgr","GetPaperdollState",vec![],Value::Int(0))),
        (5,Step::ok(&before_selection,"selection-state-consumed","charUnboundMgr","GetCharacterSelectionData",vec![],selection(&before_selection,0,0,same_race).await)),
        (0,Step::refuse(&c,"bloodline-repeat","charUnboundMgr","UpdateCharacterBloodline",vec![Value::Int(owner.character),Value::Int(1)],notify_error(text::RECUSTOMIZATION_UNAVAILABLE))),
        (2,Step::ok(&prechosen,"chosen-bases-bloodline","charUnboundMgr","UpdateCharacterBloodline",vec![Value::Int(chosen.character),Value::Int(same_race)],Value::None)),
        (3,Step::refuse(&account,"account-store","paperDollServer","UpdateExistingCharacterFull",args(owner.character,full.clone()),user_error(messages::MSG_CHARACTER_NOT_FOUND,vec![]))),
        (6,Step::ok(&initial_editor,"initial-gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(initial.character),Value::Int(0)],Value::None)),
        (6,Step::ok(&initial_editor,"initial-full","paperDollServer","UpdateExistingCharacterFull",vec![Value::Int(initial.character),full.clone(),portrait.clone(),Value::Bool(false)],Value::None)),
        (6,Step::ok(&initial_editor,"initial-consumed","charMgr","GetPaperdollState",vec![],Value::Int(0))),
        (7,Step::ok(&forced_editor,"forced-gender","charUnboundMgr","UpdateCharacterGender",vec![Value::Int(forced.character),Value::Int(0)],Value::None)),
        (7,Step::ok(&forced_editor,"forced-full","paperDollServer","UpdateExistingCharacterFull",vec![Value::Int(forced.character),full.clone(),portrait.clone(),Value::Bool(false)],Value::None)),
        (7,Step::ok(&forced_editor,"forced-consumed","charMgr","GetPaperdollState",vec![],Value::Int(0))),
    ];
    let mut current=session(&c);
    let mut initial_session=session(&initial_editor); let mut forced_session=session(&forced_editor);
    for (actor,step) in &mut steps {
        if *actor==0 {
            step.before=current.clone(); step.after=current.clone();
            if step.error.is_null() && matches!(step.method,"UpdateCharacterGender"|"UpdateCharacterBloodline") {
                let field=if step.method=="UpdateCharacterGender" {"genderID"} else {"bloodlineID"};
                step.after[field]=json!(step.args[1].as_int().unwrap());
                let gender=step.after["genderID"].as_i64().unwrap();
                step.notifications=vec![notification(owner.character,current.clone(),"OnCfgDataChanged",vec![Value::str("eveowners"),owner_row(owner.character,&name,gender)])];
            }
            current=step.after.clone();
        } else if *actor==1 {
            step.notifications=vec![notification(owner.character,current.clone(),"OnCharacterHandler",vec![])];
        } else if *actor==2 {
            step.after["bloodlineID"]=json!(same_race);
        } else if matches!(*actor,6|7) {
            let current=if *actor==6 {&mut initial_session} else {&mut forced_session};
            step.before=current.clone();
            if step.method=="UpdateCharacterGender" {current["genderID"]=json!(0);}
            step.after=current.clone();
        }
    }
    let mut capture=Capture::freeze("recustomization","services::character::profile_tests::recustomization::recustomization_lifecycle",&steps.iter().map(|(_,s)|s.clone()).collect::<Vec<_>>());
    let result=crate::tests::catch_scenario(async {
        for (actor,step) in &steps {
            if *actor==0 {recipients[0].session=step.before.clone();}
            let client=match actor {0=>&mut c,1=>&mut admin,2=>&mut prechosen,3=>&mut account,4=>&mut gone,5=>&mut before_selection,6=>&mut initial_editor,_=>&mut forced_editor};
            capture.call(client,step).await; capture.channels(step,&mut recipients);
            if *actor==0 {recipients[0].session=step.after.clone();}
        }
        let frozen=attributes::respec(&db,owner.character).await.unwrap().unwrap();
        assert_eq!(frozen.bases.as_deref(),Some(expected_bases.as_slice())); assert_eq!(frozen.free_respecs,3);
        assert_eq!(frozen.last_respec_date,Some(123)); assert_eq!(frozen.next_timed_respec,Some(456));
        let preserved=attributes::respec(&db,chosen.character).await.unwrap().unwrap();
        assert_eq!(preserved.bases,Some(vec![20,21,22,23,24])); assert_eq!(preserved.free_respecs,4);
        assert_eq!(preserved.last_respec_date,Some(789)); assert_eq!(preserved.next_timed_respec,Some(987));
        assert_eq!(purchase_count(&db,owner.account).await,before_purchases);
        let effective=infinity_social::skills::attributes::base_character_attributes(&db,&c.sde,owner.character).await.unwrap();
        assert_eq!(infinity_core::consts::dogma::CHAR_ATTRIBUTES.map(|id|effective[&id] as i32).as_slice(),expected_bases.as_slice());
        capture.finish();
    }).await;
    c.world.unregister_pilot_generation(owner.character,None);
    cleanup(&db,&[owner,chosen,foreign,deleted,gm,initial,forced]).await;
    if let Err(error)=result {std::panic::resume_unwind(error);}
}
