//! GM rename lifecycle, real notification channels, search and XMPP owner profile.
//! Mirrors character_rename_svc.py and xmppchatsvc.py against game.characters.
//! The local XMPP handshake is needed because existing chat test helpers are
//! private and runtime-feature gated; no production visibility is widened.
use super::{capture::{Capture,Step,Recipient,notification,session},cleanup,selected};
use crate::services::tests::fixture;
use infinity_core::{consts::{GM_ROLES,TYPE_CHARACTER,search},messages::{self,character_profile as text}};
use infinity_service::{call::{notify_error,user_error},values::row};
use marshal::Value;
use tokio::io::{AsyncReadExt,AsyncWriteExt};

async fn read_xml(socket:&mut tokio::net::TcpStream,end:&str)->String {
    tokio::time::timeout(std::time::Duration::from_secs(5),async {
        let mut bytes=vec![];
        while !bytes.ends_with(end.as_bytes()) {let mut b=[0]; assert_eq!(socket.read(&mut b).await.unwrap(),1); bytes.push(b[0]);}
        String::from_utf8(bytes).unwrap()
    }).await.expect("XMPP response deadline")
}
async fn hub_owner(c:&crate::client::Client,character:i64,name:&str) {
    use base64::Engine;
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut socket=tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (accepted,_)=listener.accept().await.unwrap();
    let hub=c.chat.clone();
    let token=hub.token_for(character);
    let task=tokio::spawn(async move {crate::chat::connection(accepted,hub,std::time::Duration::from_secs(5),std::time::Instant::now()+std::time::Duration::from_secs(30)).await.unwrap();});
    let result=crate::tests::catch_scenario(async {
        socket.write_all(b"<stream:stream xmlns:stream='http://etherx.jabber.org/streams'>").await.unwrap();
        read_xml(&mut socket,"</stream:features>").await;
        let auth=base64::engine::general_purpose::STANDARD.encode(format!("\0{character}\0{token}"));
        socket.write_all(format!("<auth xmlns='urn:ietf:params:xml:ns:xmpp-sasl' mechanism='PLAIN'>{auth}</auth>").as_bytes()).await.unwrap();
        assert!(read_xml(&mut socket,"/>").await.contains("success"));
        socket.write_all(b"<stream:stream xmlns:stream='http://etherx.jabber.org/streams'>").await.unwrap();
        read_xml(&mut socket,"</stream:features>").await;
        socket.write_all(b"<iq type='set' id='bind'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'><resource>profile</resource></bind></iq>").await.unwrap();
        assert!(read_xml(&mut socket,"</iq>").await.contains("type='result'"));
        let room=format!("corp_1@conference.{}",c.cfg.chat.domain);
        socket.write_all(format!("<presence id='profile' to='{room}/{character}'/>").as_bytes()).await.unwrap();
        let presence=read_xml(&mut socket,"</presence>").await;
        assert!(presence.contains(name),"committed Hub owner profile: {presence}");
    }).await;
    task.abort(); let _=task.await;
    if let Err(error)=result {std::panic::resume_unwind(error);}
}
fn query(name:&str)->Vec<Value> {vec![Value::unicode(name),Value::list([Value::Int(search::CHARACTER)]),Value::Int(search::EXACT_PHRASE_ONLY)]}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn rename_lifecycle() {
    crate::tests::init_config();
    assert!(infinity_config::game().characters.rename_enabled,"rename scenario requires enabled configuration");
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner=fixture::create(&db).await.unwrap(); let observer=fixture::create(&db).await.unwrap(); let gm=fixture::create(&db).await.unwrap();
    let deleted=fixture::create(&db).await.unwrap();
    let old=format!("Profile Before {}",owner.character); let new=format!("Profile After {}",owner.character); let occupied=format!("Profile Taken {}",observer.character);
    for (id,name) in [(owner.character,&old),(observer.character,&occupied)] {db.execute("UPDATE game.characters SET name=$2 WHERE character_id=$1",&[&id,&name]).await.unwrap();}
    db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1",&[&deleted.character]).await.unwrap();
    let (mut c,_peer)=selected(&db,owner).await;
    c.session.apply(vec![("genderID",Value::Int(1)),("bloodlineID",Value::Int(1)),("corpid",Value::Int(1))]);
    let (mut admin,_gm_peer)=selected(&db,gm).await; admin.login.role=GM_ROLES; admin.world=c.world.clone(); admin.chat=c.chat.clone();
    let (mut denied,_denied_peer)=selected(&db,observer).await; denied.world=c.world.clone(); denied.chat=c.chat.clone();
    let (mut forged,_forged_peer)=selected(&db,owner).await; forged.login.user_id=observer.account;
    let (mut gone,_gone_peer)=selected(&db,deleted).await;
    let (mut unselected,_none_peer)=selected(&db,owner).await; unselected.session.apply(vec![("charid",Value::None)]);
    let mut recipients=[Recipient::register(&c,owner.character,session(&c)),Recipient::register(&c,observer.character,session(&denied))];
    c.world.set_online_session(owner.character,infinity_core::session::OnlineSession::from_session(&c.session));
    c.world.set_online_session(observer.character,infinity_core::session::OnlineSession::from_session(&denied.session));
    c.chat.set_profile(owner.character,&old,1,1,None,None,0);
    let command=format!("/grantrename {}",owner.character);
    let slash_denied=user_error(messages::MSG_SLASH_ERROR,vec![("reason".into(),Value::unicode(messages::gm::GM_ROLE_REQUIRED))]);
    let owner_row=row(Value::list(["ownerID","ownerName","typeID","gender","ownerNameID"].map(Value::str)),vec![Value::Int(owner.character),Value::unicode(&new),Value::Int(TYPE_CHARACTER as i64),Value::Int(1),Value::None]);
    let mut grant=Step::ok(&admin,"grant","slash","SlashCmd",vec![Value::unicode(&command)],Value::unicode(messages::gm::character_profile::gm_grant_rename(owner.character,1)));
    grant.notifications=vec![notification(owner.character,session(&c),"OnRenameChanceByGMChanged",vec![Value::Bool(true)])];
    let mut second_grant=Step::ok(&admin,"grant-second","slash","SlashCmd",vec![Value::unicode(&command)],Value::unicode(messages::gm::character_profile::gm_grant_rename(owner.character,2)));
    second_grant.notifications=grant.notifications.clone();
    let mut rename=Step::ok(&c,"rename","charMgr","Rename",vec![Value::unicode(&new)],Value::None);
    rename.notifications=vec![notification(owner.character,session(&c),"OnRenameChanceByGMChanged",vec![Value::Bool(false)]),notification(owner.character,session(&c),"OnCfgDataChanged",vec![Value::str("eveowners"),owner_row.clone()]),notification(observer.character,session(&denied),"OnCfgDataChanged",vec![Value::str("eveowners"),owner_row])];
    let steps=vec![
        (0,Step::ok(&c,"details-empty","characterRenameMgr","GetDetails",vec![],Value::dict([("byGM",Value::Int(0))]))),
        (0,Step::refuse(&c,"without-chance","charMgr","Rename",vec![Value::unicode(&new)],notify_error(text::RENAME_UNAVAILABLE))),
        (2,Step::refuse(&denied,"grant-no-role","slash","SlashCmd",vec![Value::unicode(&command)],slash_denied)),
        (1,grant),
        (1,second_grant),
        (0,Step::ok(&c,"details-granted","characterRenameMgr","GetDetails",vec![],Value::dict([("byGM",Value::Int(2))]))),
        (0,Step::refuse(&c,"collision","charMgr","Rename",vec![Value::unicode(occupied.to_uppercase())],user_error(messages::MSG_CHAR_NAME_INVALID,vec![]))),
        (0,Step::ok(&c,"collision-preserves-chance","characterRenameMgr","GetDetails",vec![],Value::dict([("byGM",Value::Int(2))]))),
        (3,Step::refuse(&forged,"foreign-account","charMgr","Rename",vec![Value::unicode(&new)],notify_error(text::INVALID_CHARACTER))),
        (4,Step::refuse(&gone,"deleted","charMgr","Rename",vec![Value::unicode(&new)],notify_error(text::INVALID_CHARACTER))),
        (5,Step::refuse(&unselected,"unselected","charMgr","Rename",vec![Value::unicode(&new)],notify_error(text::INVALID_CHARACTER))),
        (0,rename),
        (0,Step::ok(&c,"details-consumed","characterRenameMgr","GetDetails",vec![],Value::dict([("byGM",Value::Int(1))]))),
        (0,Step::ok(&c,"search-new","search","QuickQuery",query(&new),Value::list([Value::Int(owner.character)]))),
        (0,Step::ok(&c,"search-old","search","QuickQuery",query(&old),Value::list([]))),
    ];
    let mut capture=Capture::freeze("rename","services::character::profile_tests::rename::rename_lifecycle",&steps.iter().map(|(_,s)|s.clone()).collect::<Vec<_>>());
    let result=crate::tests::catch_scenario(async {
        for (actor,step) in &steps {
            let client=match actor {0=>&mut c,1=>&mut admin,2=>&mut denied,3=>&mut forged,4=>&mut gone,_=>&mut unselected};
            capture.call(client,step).await; capture.channels(step,&mut recipients);
        }
        hub_owner(&c,owner.character,&new).await;
        assert_eq!(db.query_one("SELECT name FROM game.characters WHERE character_id=$1",&[&owner.character]).await.unwrap().get::<_,String>("name"),new);
        capture.finish();
    }).await;
    for f in [owner,observer] {c.world.unregister_pilot_generation(f.character,None);}
    cleanup(&db,&[owner,observer,gm,deleted]).await;
    if let Err(error)=result {std::panic::resume_unwind(error);}
}
