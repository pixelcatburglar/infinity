//! Default corporation group reads, immutable guards and real roster transitions.
//! Baseline corporation/skills are shared fixtures; joins, kicks, role updates and
//! succession use root RPCs. Bookmark reads and the existing Skyhook ACL selector
//! are real consumers, not a second permission model. Den extraction is personal
//! ownership; its workforce fuel dependency shares Hub ACLs, not a Den ACL RPC.
use super::*;
use crate::services::tests::{self, fixture, journal::{self, Capture, CONTACTS_ACCESS}};
use infinity_social::access_groups::{authority, ADMIN, MEMBER};
use infinity_core::{consts::ROLE_DIRECTOR, messages};
use infinity_service::values::value_field;
use serde_json::{json, Value as Json};

const EXACT: &str = "services::access_groups_tests::corporation::default_corporation_group_tracks_current_roster";
// Corporation Management from the client corporation creation/CEO eligibility contract.
const MANAGEMENT: i32 = 3363;

fn scalar(kind: &str, value: impl Into<Json>) -> Json { journal::scalar(kind, value.into()) }
fn list(items: Vec<Json>) -> Json { json!({"type":"list","items":items}) }
fn keyval(fields: Vec<(&str, Json)>) -> Json { json!({"type":"keyval","fields":fields}) }
fn roster(rows: &[(i64, i32)]) -> Json {
    let mut rows = rows.to_vec(); rows.sort_unstable_by_key(|r| r.0);
    list(rows.into_iter().map(|(id, kind)| keyval(vec![("memberID",scalar("int",id)),("membershipType",scalar("int",i64::from(kind)))])).collect())
}
fn group_row(group: i64, corp: i64, name: &str, kind: i32, admins: &[i64]) -> Json {
    keyval(vec![("groupID",scalar("int",group)),("creatorID",scalar("int",corp)),("name",scalar("text",name)),
        ("description",scalar("text","")),("membershipType",scalar("int",i64::from(kind))),
        ("admins",list(admins.iter().map(|id| scalar("int",*id)).collect()))])
}
async fn call(client: &mut Client, service: &str, method: &str, args: &[Value], bound: Option<i64>) -> Result<Value, CallError> {
    let kwargs = Value::Dict(vec![]); let binding = bound.map(Value::Int);
    crate::services::dispatch(client, &Call { request:None,service,method,args,kwargs:&kwargs,bound:binding.is_some(),bind_params:binding.as_ref() }).await
}
async fn role(client: &mut Client, corp: i64, target: i64, mask: i64) {
    let mut args = vec![Value::None; 15]; args[0]=Value::Int(target); args[4]=Value::Int(mask);
    call(client,"corpRegistry","UpdateMember",&args,Some(corp)).await.unwrap();
}
async fn consumer(client: &mut Client, folder: i64, group: i64, member: bool, admin: bool) {
    assert_eq!(call(client,"accessGroupBookmarkMgr","GetFolderInfo",&[Value::Int(folder)],None).await.is_ok(), member);
    assert_eq!(crate::services::skyhooks::authority::acl(&client.db,client.session.int("charid").unwrap(),Some(group)).await.is_ok(), admin);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn default_corporation_group_tracks_current_roster() {
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo=fixture::create(&db).await.unwrap();
    let successor=fixture::create(&db).await.unwrap();
    let member=fixture::create(&db).await.unwrap();
    let people=[ceo.character,successor.character,member.character];
    let corp=fixture::create_corporation(&db,ceo.character,60000001).await.unwrap();
    fixture::assign_corporation(&db,ceo.character,corp,ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db,successor.character,corp,0).await.unwrap();
    db.execute("UPDATE game.corporations SET member_limit=10,is_recruiting=true WHERE corporation_id=$1",&[&corp]).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=60000001 WHERE character_id=ANY($1)",&[&people.as_slice()]).await.unwrap();
    let level=i32::try_from(infinity_config::game().corporations.min_management_skill_level).unwrap().max(1);
    db.execute("INSERT INTO game.skills(character_id,type_id,level,skill_points) VALUES ($1,$2,$3,0) ON CONFLICT (character_id,type_id) DO UPDATE SET level=EXCLUDED.level",&[&successor.character,&MANAGEMENT,&level]).await.unwrap();
    let test_db=db.clone();
    let result=tokio::spawn(async move {
        let (mut chief,_chief)=tests::client(test_db.clone(),ceo.character).await;
        let (mut next,_next)=tests::client(test_db.clone(),successor.character).await;
        let (mut applicant,_applicant)=tests::client(test_db.clone(),member.character).await;
        fixture::organization_content(&test_db,&chief.sde,&chief.world).await;
        for client in [&mut chief,&mut next] {client.session.apply(vec![("corpid",Value::Int(corp)),("stationid",Value::Int(60000001))]);}
        applicant.session.apply(vec![("stationid",Value::Int(60000001))]);
        assert!(!infinity_storage::dao::access_groups::groups(&test_db).await.unwrap().iter().any(|g|g.creator_id==corp));
        let name: String=test_db.query_one("SELECT name FROM game.corporations WHERE corporation_id=$1",&[&corp]).await.unwrap().get("name");
        // Bootstrap discovers the generated group ID; the independent wire oracle
        // is frozen below before any captured read, guard or roster transition.
        let first=rpc(&mut chief,"GetMyGroups",&[]).await.unwrap();
        let groups=first.items().unwrap();
        let own=groups.iter().filter(|g|value_field(g,"creatorID")==Some(&Value::Int(corp))).collect::<Vec<_>>();
        assert_eq!(own.len(),1);
        let group=value_field(own[0],"groupID").unwrap().as_int().unwrap();
        assert_eq!(value_field(own[0],"name").unwrap().as_text().unwrap(),name);
        assert_eq!(rpc(&mut chief,"GetMyGroups",&[]).await.unwrap(),first);
        let baseline=[(ceo.character,ADMIN),(successor.character,MEMBER)];
        let mut plan=Vec::new();
        let metadata=group_row(group,corp,&name,ADMIN,&[ceo.character]);
        for (id,method,args,expected) in [
            ("my-groups","GetMyGroups",json!([]),list(vec![metadata.clone()])),
            ("group","GetGroup",json!([group]),metadata.clone()),
            ("groups-many","GetGroupsMany",json!([[group]]),list(vec![metadata.clone()])),
            ("members","GetMembers",json!([group]),roster(&baseline)),
            ("members-many","GetMembersForMultipleGroups",json!([[group]]),json!({"type":"dict","items":[[scalar("int",group),roster(&baseline)]]})),
            ("logs","GetGroupLogs",json!([group]),list(vec![])),
        ] {journal::plan_call(&mut plan,id,ceo.character,"ownerGroupManager",method,args,expected);}
        let guards=[("guard-add","AddMembers",vec![Value::Int(group),grants(&[(member.character,MEMBER)])],json!([group,{(member.character.to_string()):MEMBER}])),
            ("guard-remove","DeleteMembers",vec![Value::Int(group),ids(&[ceo.character])],json!([group,[ceo.character]])),
            ("guard-types","UpdateMembershipTypes",vec![Value::Int(group),ids(&[successor.character]),Value::Int(ADMIN.into())],json!([group,[successor.character],ADMIN])),
            ("guard-name","UpdateName",vec![Value::Int(group),Value::unicode("changed")],json!([group,"changed"])),
            ("guard-description","UpdateDescription",vec![Value::Int(group),Value::unicode("changed")],json!([group,"changed"])),
            ("guard-delete","Delete",vec![Value::Int(group)],json!([group]))];
        for (id,method,_,args) in &guards {
            journal::plan_call(&mut plan,id,ceo.character,"ownerGroupManager",method,args.clone(),json!({"type":"error","message":messages::MSG_CUSTOM_NOTIFY,"params":{"type":"dict","items":[[scalar("text","notify"),scalar("text",messages::access_groups::CORP_OWNED)]]}}));
        }
        journal::plan_call(&mut plan,"joined",ceo.character,"ownerGroupManager","GetMembers",json!([group]),roster(&[(ceo.character,ADMIN),(successor.character,MEMBER),(member.character,MEMBER)]));
        journal::plan_call(&mut plan,"exited",member.character,"ownerGroupManager","GetGroup",json!([group]),group_row(group,corp,&name,NONE,&[ceo.character]));
        journal::plan_call(&mut plan,"promoted",ceo.character,"ownerGroupManager","GetMembers",json!([group]),roster(&[(ceo.character,ADMIN),(successor.character,ADMIN)]));
        journal::plan_call(&mut plan,"demoted",ceo.character,"ownerGroupManager","GetMembers",json!([group]),roster(&baseline));
        journal::plan_call(&mut plan,"handed-over",successor.character,"ownerGroupManager","GetMembers",json!([group]),roster(&[(ceo.character,ADMIN),(successor.character,ADMIN)]));
        journal::plan_call(&mut plan,"persisted",successor.character,"ownerGroupManager","GetMyGroups",json!([]),list(vec![group_row(group,corp,&name,ADMIN,&[successor.character])]));
        let mut capture=Capture::freeze(CONTACTS_ACCESS,"corp-access",EXACT,plan);
        for (id,method,args) in [("my-groups","GetMyGroups",vec![]),("group","GetGroup",vec![Value::Int(group)]),("groups-many","GetGroupsMany",vec![ids(&[group])]),("members","GetMembers",vec![Value::Int(group)]),("members-many","GetMembersForMultipleGroups",vec![ids(&[group])]),("logs","GetGroupLogs",vec![Value::Int(group)])] {
            capture.call(&mut chief,id,"ownerGroupManager",method,&args,None).await.unwrap();
        }
        for (id,method,args,_) in guards {assert!(capture.call(&mut chief,id,"ownerGroupManager",method,&args,None).await.is_err());}
        assert!(infinity_storage::dao::access_groups::logs(&test_db,group).await.unwrap().is_empty());
        assert!(infinity_storage::dao::access_groups::members(&test_db,group).await.unwrap().is_empty());
        let folder=call(&mut chief,"accessGroupBookmarkMgr","AddFolder",&[Value::Bool(false),Value::unicode("corp shared"),Value::unicode(""),Value::Int(group),Value::None,Value::None,Value::None],None).await.unwrap();
        let folder=value_field(&folder,"folderID").unwrap().as_int().unwrap();
        consumer(&mut applicant,folder,group,false,false).await;
        call(&mut applicant,"corpRegistry","InsertApplication",&[Value::Int(corp),Value::unicode("join")],None).await.unwrap();
        let application:i64=test_db.query_one("SELECT application_id FROM game.corp_applications WHERE corporation_id=$1 AND character_id=$2 ORDER BY application_id DESC LIMIT 1",&[&corp,&member.character]).await.unwrap().get("application_id");
        for (client,status,bound) in [(&mut chief,6,corp),(&mut applicant,2,1)] {
            call(client,"corpRegistry","UpdateApplicationOffer",&[Value::Int(application),Value::Int(member.character),Value::Int(corp),Value::unicode("join"),Value::Int(status),Value::unicode(""),Value::None],Some(bound)).await.unwrap();
        }
        assert_eq!(authority::membership(&test_db,member.character,group).await.unwrap(),MEMBER);
        consumer(&mut applicant,folder,group,true,false).await;
        capture.call(&mut chief,"joined","ownerGroupManager","GetMembers",&[Value::Int(group)],None).await.unwrap();
        call(&mut chief,"corpRegistry","KickOutMember",&[Value::Int(member.character)],Some(corp)).await.unwrap();
        // Deliberately retain the old session corporation: current database
        // affiliation, not this stale session, must revoke every ACL consumer.
        applicant.session.apply(vec![("corpid",Value::Int(corp))]);
        assert_eq!(authority::membership(&test_db,member.character,group).await.unwrap(),NONE);
        consumer(&mut applicant,folder,group,false,false).await;
        capture.call(&mut applicant,"exited","ownerGroupManager","GetGroup",&[Value::Int(group)],None).await.unwrap();
        role(&mut chief,corp,successor.character,ROLE_DIRECTOR).await;
        assert_eq!(authority::membership(&test_db,successor.character,group).await.unwrap(),ADMIN);
        consumer(&mut next,folder,group,true,true).await;
        capture.call(&mut chief,"promoted","ownerGroupManager","GetMembers",&[Value::Int(group)],None).await.unwrap();
        role(&mut chief,corp,successor.character,0).await;
        assert_eq!(authority::membership(&test_db,successor.character,group).await.unwrap(),MEMBER);
        consumer(&mut next,folder,group,true,false).await;
        capture.call(&mut chief,"demoted","ownerGroupManager","GetMembers",&[Value::Int(group)],None).await.unwrap();
        call(&mut chief,"corpRegistry","ResignFromCEO",&[Value::Int(successor.character)],Some(corp)).await.unwrap();
        // The established succession contract retains Director on the outgoing
        // CEO. Both are administrators until the new CEO revokes that role.
        assert_eq!(authority::membership(&test_db,ceo.character,group).await.unwrap(),ADMIN);
        assert_eq!(authority::membership(&test_db,successor.character,group).await.unwrap(),ADMIN);
        consumer(&mut chief,folder,group,true,true).await;
        consumer(&mut next,folder,group,true,true).await;
        capture.call(&mut next,"handed-over","ownerGroupManager","GetMembers",&[Value::Int(group)],None).await.unwrap();
        role(&mut next,corp,ceo.character,0).await;
        assert_eq!(authority::membership(&test_db,ceo.character,group).await.unwrap(),MEMBER);
        consumer(&mut chief,folder,group,true,false).await;
        let cold=Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let (mut reconnected,_peer)=tests::client(cold,successor.character).await;
        reconnected.session.apply(vec![("corpid",Value::Int(corp))]);
        capture.call(&mut reconnected,"persisted","ownerGroupManager","GetMyGroups",&[],None).await.unwrap();
        assert_eq!(infinity_storage::dao::access_groups::groups(&test_db).await.unwrap().iter().filter(|g|g.creator_id==corp).count(),1);
        capture.finish();
    }).await;
    db.execute("DELETE FROM game.bookmark_folders WHERE owner_id=ANY($1)",&[&people.as_slice()]).await.unwrap();
    db.execute("DELETE FROM game.access_groups WHERE creator_id=$1",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_applications WHERE corporation_id=$1",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_member_events WHERE corporation_id=$1",&[&corp]).await.unwrap();
    fixture::cleanup_corporation(&db,corp,&people,0).await.unwrap();
    for person in [ceo,successor,member] {fixture::cleanup(&db,person).await.unwrap();}
    result.unwrap();
}
