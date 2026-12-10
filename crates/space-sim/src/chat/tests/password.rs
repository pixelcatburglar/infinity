//! Real MUC credential lifecycle and live organization ACL precedence.
//! The independent oracle is frozen before the first XMPP action; every captured
//! stanza is read from an authenticated TCP connection, never reconstructed.
use super::{fixture, socket::{open, read_until, Tasks}};
use crate::{chat::Hub, db::Db, services::{chat::authority, tests::journal::{Capture, FLEET_CHAT}}, space::World};
use infinity_service::call::Call;
use infinity_storage::dao::chat_channels as dao;
use marshal::Value;
use serde_json::{json, Value as Json};
use std::sync::Arc;
use tokio::{io::AsyncWriteExt, net::{TcpListener, TcpStream}};

const OWNER: &str = "http://jabber.org/protocol/muc#owner";
const ADMIN: &str = "http://jabber.org/protocol/muc#admin";
const MUC: &str = "http://jabber.org/protocol/muc";
const USER: &str = "http://jabber.org/protocol/muc#user";
const STANZAS: &str = "urn:ietf:params:xml:ns:xmpp-stanzas";
const EXACT: &str = "chat::tests::password::capture_password_configuration_and_live_organization_access";

fn node(tag: &str, attributes: Json, children: Vec<Json>) -> Json {
    json!({"tag":tag,"attributes":attributes,"children":children})
}
fn namespaced(ns: &str, local: &str) -> String { format!("{{{ns}}}{local}") }
fn config(secret: Option<&str>) -> String {
    let password = match secret {
        Some(value) => format!("<field var='muc#roomconfig_passwordprotectedroom'><value>1</value></field><field var='muc#roomconfig_roomsecret'><value>{value}</value></field>"),
        None => "<field var='muc#roomconfig_passwordprotectedroom'><value>0</value></field>".into(),
    };
    format!("<query xmlns='{OWNER}'><x xmlns='jabber:x:data' type='submit'><field var='FORM_TYPE'><value>http://jabber.org/protocol/muc#roomconfig</value></field><field var='muc#roomconfig_membersonly'><value>0</value></field><field var='muc#roomconfig_moderatedroom'><value>0</value></field><field var='members_by_default'><value>1</value></field><field var='muc#roomconfig_allowinvites'><value>1</value></field>{password}</x></query>")
}
fn iq(id: &str, room: &str, kind: &str, query: &str) -> String {
    format!("<iq id='{id}' type='{kind}' to='{room}'>{query}</iq>")
}
fn join(id: &str, room: &str, character: i64, password: Option<&str>) -> String {
    let body = password.map(|p| format!("<x xmlns='{MUC}'><password>{p}</password></x>")).unwrap_or_default();
    format!("<presence id='{id}' to='{room}/{character}'>{body}</presence>")
}
async fn exchange(socket: &mut TcpStream, request: &str, tag: &str, id: &str) -> String {
    socket.write_all(request.as_bytes()).await.unwrap();
    loop {
        let received = read_until(socket, &format!("</{tag}>")).await;
        // Earlier broadcast presence/subjects may precede this reply on the stream.
        let start = received.rfind(&format!("<{tag} ")).unwrap();
        let stanza = &received[start..];
        if stanza.contains(&format!("id='{id}'")) { return stanza.to_owned(); }
    }
}
async fn leave(socket: &mut TcpStream, room: &str, character: i64) {
    socket.write_all(format!("<presence type='unavailable' to='{room}/{character}'/>").as_bytes()).await.unwrap();
    loop { if read_until(socket, "</presence>").await.contains("type='unavailable'") { break; } }
}
fn plan(id: &str, request: Json, response: Json) -> Json {
    json!({"id":id,"kind":"xmpp","stream":"xmpp","expected":{"request":request,"response":response}})
}
fn config_plan(id: &str, room: &str, protected: bool) -> Json {
    let value = json!({"tag":"{jabber:x:data}value","attributes":{},"text":if protected {"1"} else {"0"},"children":[]});
    let field = node("{jabber:x:data}field", json!({"var":"muc#roomconfig_passwordprotectedroom"}), vec![value]);
    let mut fields = vec![field];
    if protected {
        let secret = if id == "set-password" { "first-secret" } else { "second-secret" };
        fields.push(node("{jabber:x:data}field", json!({"var":"muc#roomconfig_roomsecret"}), vec![json!({"tag":"{jabber:x:data}value","attributes":{},"text":secret,"children":[]})]));
    }
    plan(id, node("iq", json!({"id":id,"type":"set","to":room}), vec![node(&namespaced(OWNER,"query"), json!({}), vec![node("{jabber:x:data}x", json!({"type":"submit"}), fields)])]), node("iq", json!({"id":id,"type":"result"}), vec![]))
}
fn join_plan(id: &str, room: &str, character: i64, accepted: bool) -> Json {
    let response = if accepted {
        node("presence", json!({"id":id}), vec![node(&namespaced(USER,"x"), json!({}), vec![node(&namespaced(USER,"status"), json!({"code":"110"}), vec![])])])
    } else {
        node("presence", json!({"id":id,"type":"error"}), vec![node("error", json!({"type":"auth","code":"401"}), vec![node(&namespaced(STANZAS,"not-authorized"), json!({}), vec![])])])
    };
    let password = match id { "wrong-password" => Some("wrong-secret"), "correct-password" | "old-password" => Some("first-secret"), "new-password" => Some("second-secret"), _ => None };
    let children = password.map(|text| vec![node(&namespaced(MUC,"x"),json!({}),vec![json!({"tag":namespaced(MUC,"password"),"attributes":{},"text":text,"children":[]})])]).unwrap_or_default();
    plan(id, node("presence", json!({"id":id,"to":format!("{room}/{character}")}), children), response)
}
fn configuration_read_plan(id: &str, room: &str, allowed: bool) -> Json {
    let response = if allowed {
        node("iq",json!({"id":id,"type":"result"}),vec![node(&namespaced(OWNER,"query"),json!({}),vec![node("{jabber:x:data}x",json!({"type":"form"}),vec![])])])
    } else {
        node("iq",json!({"id":id,"type":"error"}),vec![node("error",json!({"code":"403"}),vec![node(&namespaced(STANZAS,"forbidden"),json!({}),vec![])])])
    };
    plan(id,node("iq",json!({"id":id,"type":"get","to":room}),vec![node(&namespaced(OWNER,"query"),json!({}),vec![])]),response)
}
async fn observed(capture: &mut Capture, socket: &mut TcpStream, id: &str, request: String, tag: &str) -> String {
    let response = exchange(socket, &request, tag, id).await;
    capture.xmpp(id, &request, &response);
    if matches!(id, "missing-password" | "wrong-password" | "old-password") {
        assert!(response.contains("type='error'") && response.contains("code='401'") && response.contains("<not-authorized"), "{response}");
    } else if matches!(id, "former-config" | "former-join") {
        assert!(response.contains("type='error'") && response.contains("code='403'") && response.contains("<forbidden"), "{response}");
    } else if tag == "presence" {
        assert!(response.contains("code='110'"), "{response}");
    } else {
        assert!(response.contains("type='result'"), "{response}");
    }
    response
}
async fn set_affiliation(socket: &mut TcpStream, room: &str, target: i64, kind: &str, affiliation: &str) {
    let query = format!("<query xmlns='{ADMIN}'><item jid='{target}@chat.test' affiliation='{affiliation}'><reason>{kind}</reason></item></query>");
    assert!(exchange(socket, &iq("acl",room,"set",&query), "iq", "acl").await.contains("type='result'"));
}

async fn run(exact: &'static str) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await;
    let guest = fixture::create(&db).await;
    let (corp, alliance) = fixture::organization(&db, owner.id).await;
    db.execute("UPDATE game.characters SET corp_roles=$1 WHERE character_id=$2", &[&infinity_core::consts::ROLE_DIRECTOR,&owner.id]).await.unwrap();
    db.execute("UPDATE game.characters SET corporation_id=$1,station_id=1 WHERE character_id=$2", &[&corp,&guest.id]).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let sde = Arc::new(crate::sde::load(&test_db).await.unwrap());
        let world = World::new(test_db.clone(),sde.clone(),1);
        crate::services::tests::fixture::organization_content(&test_db, &sde, &world).await;
        let hub = Hub::new("chat.test",test_db.clone(),world.clone());
        let (mut owner_client,_owner_peer) = fixture::client(test_db.clone(),sde.clone(),world.clone(),hub.clone()).await;
        let (mut guest_client,_guest_peer) = fixture::client(test_db.clone(),sde,world.clone(),hub.clone()).await;
        owner_client.change_session(vec![("charid",Value::Int(owner.id)),("corpid",Value::Int(corp)),("allianceid",Value::Int(alliance)),("corprole",Value::Int(infinity_core::consts::ROLE_DIRECTOR))]);
        guest_client.change_session(vec![("charid",Value::Int(guest.id)),("corpid",Value::Int(corp)),("allianceid",Value::Int(alliance)),("stationid",Value::Int(1))]);
        let channel = dao::create_player(&test_db,owner.id,&format!("Password flow {}",owner.id)).await.unwrap();
        let room = format!("{}@conference.chat.test",channel.name);
        let mut expected = vec![config_plan("set-password",&room,true)];
        for (id,accepted) in [("missing-password",false),("wrong-password",false),("correct-password",true)] { expected.push(join_plan(id,&room,guest.id,accepted)); }
        expected.push(config_plan("change-password",&room,true));
        for (id,accepted) in [("old-password",false),("new-password",true)] { expected.push(join_plan(id,&room,guest.id,accepted)); }
        expected.push(config_plan("clear-password",&room,false));
        expected.push(join_plan("cleared-password",&room,guest.id,true));
        let rules = [(corp,"corporation"),(alliance,"alliance")].into_iter().map(|(id,kind)| {
            let mut reason = node(&namespaced(ADMIN,"reason"),json!({}),vec![]); reason["text"] = json!(kind);
            node(&namespaced(ADMIN,"item"),json!({"jid":format!("{id}@chat.test"),"affiliation":"member"}),vec![reason])
        }).collect();
        expected.push(plan("organization-rules",node("iq",json!({"id":"organization-rules","type":"get","to":room}),vec![node(&namespaced(ADMIN,"query"),json!({}),vec![node(&namespaced(ADMIN,"item"),json!({"affiliation":"member"}),vec![])])]),node("iq",json!({"id":"organization-rules","type":"result"}),vec![node(&namespaced(ADMIN,"query"),json!({}),rules)])));
        for (id,observed) in [
            ("corporation-over-alliance",json!({"affiliation":"member"})),
            ("corporation-outcast",json!({"admitted":false})),
            ("character-over-corporation",json!({"affiliation":"admin"})),
            ("former-occupant-removed",json!({"occupied":false})),
        ] { expected.push(json!({"id":id,"kind":"state","stream":guest.id.to_string(),"observed":observed})); }
        expected.push(configuration_read_plan("corp-config",&room,true));
        expected.push(configuration_read_plan("former-config",&room,false));
        expected.push(join_plan("alliance-rejoin",&room,guest.id,true));
        expected.push(plan("former-join",
            node("presence",json!({"id":"former-join","to":format!("{room}/{}",guest.id)}),vec![]),
            node("presence",json!({"id":"former-join","type":"error"}),vec![node("error",json!({"code":"403"}),vec![node(&namespaced(STANZAS,"forbidden"),json!({}),vec![])])])));
        let mut capture = Capture::freeze(FLEET_CHAT,"chat",exact,expected);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut tasks = Tasks(vec![]);
        let mut a = open(&listener,&hub,&mut tasks,owner.id).await;
        let mut b = open(&listener,&hub,&mut tasks,guest.id).await;
        assert!(exchange(&mut a,&join("owner",&room,owner.id,None),"presence","owner").await.contains("code='110'"));
        observed(&mut capture,&mut a,"set-password",iq("set-password",&room,"set",&config(Some("first-secret"))),"iq").await;
        let form = exchange(&mut a,&iq("password-form",&room,"get",&format!("<query xmlns='{OWNER}'/>")),"iq","password-form").await;
        assert!(form.contains("var='muc#roomconfig_passwordprotectedroom' type='boolean'><value>1</value>"), "{form}");
        assert!(!form.contains("roomsecret") && !form.contains("first-secret"));
        let persisted = dao::password_hash(&test_db,&channel.name).await.unwrap().unwrap();
        assert!(crate::services::password::encoded_valid(&persisted));
        assert_ne!(persisted.as_slice(),b"first-secret");
        for (id,password,accepted) in [("missing-password",None,false),("wrong-password",Some("wrong-secret"),false),("correct-password",Some("first-secret"),true)] {
            let response = observed(&mut capture,&mut b,id,join(id,&room,guest.id,password),"presence").await;
            assert_eq!(response.contains("code='110'"),accepted,"{response}");
        }
        leave(&mut b,&room,guest.id).await;
        observed(&mut capture,&mut a,"change-password",iq("change-password",&room,"set",&config(Some("second-secret"))),"iq").await;
        assert_ne!(dao::password_hash(&test_db,&channel.name).await.unwrap().unwrap(),persisted);
        observed(&mut capture,&mut b,"old-password",join("old-password",&room,guest.id,Some("first-secret")),"presence").await;
        // A new transport hub has no credential cache: persistence alone admits.
        let restarted = Hub::new("chat.test",test_db.clone(),world.clone());
        let mut restarted_socket = open(&listener,&restarted,&mut tasks,guest.id).await;
        observed(&mut capture,&mut restarted_socket,"new-password",join("new-password",&room,guest.id,Some("second-secret")),"presence").await;
        leave(&mut restarted_socket,&room,guest.id).await;
        drop(restarted_socket);
        observed(&mut capture,&mut a,"clear-password",iq("clear-password",&room,"set",&config(None)),"iq").await;
        assert!(dao::password_hash(&test_db,&channel.name).await.unwrap().is_none());
        observed(&mut capture,&mut b,"cleared-password",join("cleared-password",&room,guest.id,None),"presence").await;
        for (id,kind) in [(corp,"corporation"),(alliance,"alliance")] { set_affiliation(&mut a,&room,id,kind,"member").await; }
        observed(&mut capture,&mut a,"organization-rules",iq("organization-rules",&room,"get",&format!("<query xmlns='{ADMIN}'><item affiliation='member'/></query>")),"iq").await;
        // Explicit character > corporation > alliance, irrespective of grant strength.
        set_affiliation(&mut a,&room,alliance,"alliance","outcast").await;
        let guest_session = world.online_session(guest.id).unwrap();
        let corporation_grant = authority::admit(&test_db,world.sde(),&guest_session,&channel.name).await.unwrap().unwrap();
        assert_eq!(corporation_grant.affiliation,"member");
        capture.state("corporation-over-alliance",json!({"affiliation":corporation_grant.affiliation}));
        set_affiliation(&mut a,&room,corp,"corporation","outcast").await;
        let corporation_denied = authority::admit(&test_db,world.sde(),&guest_session,&channel.name).await.unwrap();
        assert!(corporation_denied.is_none());
        capture.state("corporation-outcast",json!({"admitted":corporation_denied.is_some()}));
        set_affiliation(&mut a,&room,guest.id,"character","admin").await;
        let character_grant = authority::admit(&test_db,world.sde(),&guest_session,&channel.name).await.unwrap().unwrap();
        assert_eq!(character_grant.affiliation,"admin");
        capture.state("character-over-corporation",json!({"affiliation":character_grant.affiliation}));
        // Organization admins really manage MUC configuration, not just its labels.
        assert!(exchange(&mut b,&iq("org-config",&room,"get",&format!("<query xmlns='{OWNER}'/>")),"iq","org-config").await.contains("type='result'"));
        set_affiliation(&mut a,&room,guest.id,"character","none").await;
        set_affiliation(&mut a,&room,corp,"corporation","admin").await;
        observed(&mut capture,&mut b,"corp-config",iq("corp-config",&room,"get",&format!("<query xmlns='{OWNER}'/>")),"iq").await;
        set_affiliation(&mut a,&room,alliance,"alliance","member").await;
        set_affiliation(&mut a,&room,corp,"corporation","none").await;
        observed(&mut capture,&mut b,"alliance-rejoin",join("alliance-rejoin",&room,guest.id,None),"presence").await;
        // Make the room private-to-members; the live alliance grant still admits.
        let owner_session = world.online_session(owner.id).unwrap();
        let mut closed = authority::room_config(&test_db,&owner_session,&channel.name).await.unwrap();
        closed.public = false;
        authority::configure(&test_db,&hub,&owner_session,&channel.name,closed).await.unwrap();
        let kwargs = Value::Dict(vec![]); let binding = Value::Int(corp); let args = [Value::Int(guest.id)];
        let call = Call { request:None,service:"corpRegistry",method:"KickOutMember",args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&binding) };
        crate::services::dispatch(&mut owner_client,&call).await.unwrap();
        assert!(authority::admit(&test_db,world.sde(),&guest_session,&channel.name).await.unwrap().is_none());
        let current = infinity_storage::dao::characters::members::organization(&test_db,guest.id).await.unwrap().unwrap();
        guest_client.change_session(vec![("corpid",Value::Int(current.corporation_id)),("allianceid",Value::None)]);
        // Event-driven refresh must remove an already connected occupant.
        tokio::time::timeout(std::time::Duration::from_secs(5),async {
            loop {
                if !hub.rooms.lock().unwrap().entries.get(&room).is_some_and(|members| members.contains_key(&guest.id.to_string())) { break; }
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        let occupied = hub.rooms.lock().unwrap().entries.get(&room).is_some_and(|members| members.contains_key(&guest.id.to_string()));
        capture.state("former-occupant-removed",json!({"occupied":occupied}));
        observed(&mut capture,&mut b,"former-config",iq("former-config",&room,"get",&format!("<query xmlns='{OWNER}'/>")),"iq").await;
        observed(&mut capture,&mut b,"former-join",join("former-join",&room,guest.id,None),"presence").await;
        capture.finish();
    }).await;
    db.execute("DELETE FROM game.employment_history WHERE char_id=$1",&[&guest.id]).await.unwrap();
    fixture::cleanup_organization(&db,corp,alliance).await;
    fixture::cleanup(&db,&[owner,guest]).await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external listener flock"]
async fn capture_password_configuration_and_live_organization_access() {
    run(EXACT).await;
}
