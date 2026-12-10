//! Real database, root RPC and authenticated XMPP GM moderation flows.
//! Mirrors chat_service mute/unmute and xmppchatsvc poke consumers. Uses loaded
//! SDE, durable chat restrictions/jobs and real recipient TCP notifications;
//! no client GUI or synthetic transport observations are provided.
use super::{fixture, socket::{open, presence, read_until, iq_request, Tasks}};
use crate::{chat::Hub, client::Client, db::Db, services::chat::{authority::{self, RoomConfig}, expiry,
    gm_moderation::capture::{Capture, argument, session}}, space::World};
use infinity_core::{consts::GM_ROLES, messages::{self, chat as text}};
use infinity_storage::{dao::chat_channels as dao, jobs::Job};
use marshal::Value;
use serde_json::{json, Value as Json};
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, net::{TcpListener, TcpStream}};

fn refusal(text: &str) -> Json {
    json!({"kind":"UserError","message":messages::MSG_CUSTOM_NOTIFY,"params":{"notify":text}})
}

fn expected(id: &str, client: &Client, service: &str, method: &str, args: Vec<Value>, error: Json) -> Json {
    json!({"id":id,"service":service,"method":method,"args":argument(&Value::Tuple(args)),
        "kwargs":{},"session":session(client),"expected":null,"error":error,"notifications":[]})
}

fn mute(room: &str, target: i64, seconds: i64) -> Vec<Value> {
    vec![Value::str(room),Value::Int(target),Value::unicode("moderation fixture"),Value::Int(seconds)]
}
fn unmute(room: &str, target: i64) -> Vec<Value> { vec![Value::str(room),Value::Int(target)] }
fn poke(room: &str, target: i64) -> Vec<Value> { vec![Value::Int(target),Value::str(room)] }

async fn invoke(capture: &mut Capture, client: &mut Client, id: &str, service: &str, method: &str, args: Vec<Value>) {
    let _ = capture.dispatch(client,id,service,method,args).await;
}

async fn stanza(stream: &mut TcpStream, needle: &str) -> String {
    for _ in 0..32 {
        let reply = read_until(stream,"</message>").await;
        if reply.contains(needle) { return reply; }
    }
    panic!("missing XMPP message {needle}");
}

async fn run(scenario: &'static str) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let gm = fixture::create(&db).await;
    let owner = fixture::create(&db).await;
    let absent = fixture::create(&db).await;
    let offline = fixture::create(&db).await;
    let (corp, alliance) = fixture::organization(&db, owner.id).await;
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let world = World::new(db.clone(),sde.clone(),1);
    let hub = Hub::new("chat.test",db.clone(),world.clone());
    let mut clients = Vec::new();
    let mut peers = Vec::new();
    for (index, character) in [gm,owner,absent].iter().enumerate() {
        let (mut client, peer) = fixture::client(db.clone(),sde.clone(),world.clone(),hub.clone()).await;
        client.login.user_id = character.account;
        client.login.client_id = character.account;
        client.login.session_id = character.id;
        client.session.sid = character.id;
        if index == 0 { client.login.role = GM_ROLES; }
        client.change_session(vec![("userid",Value::Int(character.account)),("charid",Value::Int(character.id)),
            ("corpid",Value::Int(if index == 1 {corp} else {1})),
            ("allianceid",if index == 1 {Value::Int(alliance)} else {Value::None}),
            ("fleetid",Value::Int(owner.id))]);
        clients.push(client); peers.push(peer);
    }
    let mut g = clients.remove(0);
    let o = clients.remove(0);
    let x = clients.remove(0);
    let receiver = session(&o);
    let receiver_account = o.login.user_id;
    let channel = dao::create_player(&db,owner.id,&format!("GM moderation {}",owner.id)).await.unwrap();
    let room_name = channel.name.clone();
    let private = dao::create_private(&db,owner.id,absent.id).await.unwrap().name;
    let owner_session = world.online_session(owner.id).unwrap();
    authority::configure(&db,&hub,&owner_session,&room_name,RoomConfig {
        display_name:channel.display_name,public:true,moderated:false,members_by_default:false,password_hash:None,
    }).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut tasks = Tasks(Vec::new());
    let mut owner_socket = open(&listener,&hub,&mut tasks,owner.id).await;
    let room = format!("{room_name}@conference.chat.test");
    let joined = presence(&mut owner_socket,&room,owner.id,"join").await;
    let owner_peer = peers.remove(1);
    let mut recipient_run = None;
    let mut owner_client = Some(o);
    if scenario == "gm_poke" {
        let client = owner_client.take().unwrap();
        let registration = crate::live_sessions::register(receiver_account,false).unwrap();
        let run = client.run(registration);
        recipient_run = Some(tokio::spawn(run));
    }
    let test_db = db.clone();
    let test_world = world.clone();
    let result = tokio::spawn(async move {
        assert!(joined.contains("role='moderator'"));
        // Keep real game/XMPP peers alive until the assertions finish or panic.
        let (_peers, _other, _tasks) = (peers,x,tasks);
        let mut owner_peer = owner_peer;
        let mut o = owner_client;
        let (gm_probe_tx, mut gm_probe) = tokio::sync::mpsc::unbounded_channel();
        let (other_probe_tx, mut other_probe) = tokio::sync::mpsc::unbounded_channel();
        if scenario == "gm_poke" {
            test_world.register_pilot(gm.id,gm_probe_tx);
            test_world.register_pilot(absent.id,other_probe_tx);
        }
        let mut oracle = Vec::new();
        if scenario == "gm_mute" {
            let c = o.as_ref().unwrap();
            for (id,service,method,args) in [
                ("owner-mute","XmppChatMgr","GMMute",mute(&room_name,owner.id,60)),
                ("owner-unmute","XmppChatMgr","GMUnmute",unmute(&room_name,owner.id)),
                ("owner-poke","mailMgr","PokePlayerAboutChatMsgGm",poke(&room_name,owner.id)),
            ] { oracle.push(expected(id,c,service,method,args,refusal(text::FORBIDDEN))); }
            for (id,method,args) in [("unselected-mute","GMMute",mute(&room_name,owner.id,60)),
                ("unselected-unmute","GMUnmute",unmute(&room_name,owner.id))] {
                let mut row = expected(id,&g,"XmppChatMgr",method,args,refusal(text::FORBIDDEN));
                row["session"]["charid"] = Json::Null; oracle.push(row);
            }
            let mut row = expected("unselected-poke",&g,"mailMgr","PokePlayerAboutChatMsgGm",poke(&room_name,owner.id),refusal(text::FORBIDDEN));
            row["session"]["charid"] = Json::Null; oracle.push(row);
            for (id,args) in [("zero-duration",mute(&room_name,owner.id,0)),("overflow-duration",mute(&room_name,owner.id,i64::MAX)),
                ("unknown-room",mute("unknown_gm_fixture",owner.id,60)),
                ("local-room",mute(&format!("local_{}",owner.id),owner.id,60)),
                ("invalid-target",mute(&room_name,0,60))] {
                oracle.push(expected(id,&g,"XmppChatMgr","GMMute",args,refusal(text::INVALID)));
            }
            for (index,name) in [room_name.clone(),private.clone(),"help_zh".into(),format!("corp_{corp}"),format!("alliance_{alliance}"),format!("fleet_{}",owner.id)].iter().enumerate() {
                oracle.push(expected(&format!("mute-{index}"),&g,"XmppChatMgr","GMMute",mute(name,owner.id,60),Json::Null));
            }
        } else if scenario == "gm_unmute" {
            oracle.push(expected("owner-unmute",o.as_ref().unwrap(),"XmppChatMgr","GMUnmute",unmute(&room_name,owner.id),refusal(text::FORBIDDEN)));
            for (id,method,args) in [("initial","GMMute",mute(&room_name,owner.id,1)),
                ("extend","GMMute",mute(&room_name,owner.id,120)),
                ("remove","GMUnmute",unmute(&room_name,owner.id)),
                ("remove-again","GMUnmute",unmute(&room_name,owner.id)),
                ("mute-member","GMMute",mute(&room_name,absent.id,60)),
                ("unmute-member","GMUnmute",unmute(&room_name,absent.id)),
                ("unmute-banned","GMUnmute",unmute(&room_name,absent.id))] {
                oracle.push(expected(id,&g,"XmppChatMgr",method,args,Json::Null));
            }
        } else {
            for (id,target,error) in [("offline",offline.id,refusal(text::POKE_ABSENT)),
                ("absent",absent.id,refusal(text::POKE_ABSENT)),("online",owner.id,Json::Null)] {
                let mut row = expected(id,&g,"mailMgr","PokePlayerAboutChatMsgGm",poke(&room_name,target),error);
                if id == "online" { row["notifications"] = json!([{"recipient":owner.id,"event":"OnCharacterPokedByGM",
                    "args":[gm.id,room_name],"receiver_session":receiver,
                    "destination":{"kind":"broadcast","event":"OnCharacterPokedByGM","narrowcast":[],"idtype":"clientID"}}]); }
                oracle.push(row);
            }
        }
        let mut capture = Capture::new(scenario,oracle);
        if scenario == "gm_mute" {
            let c = o.as_mut().unwrap();
            for (id,service,method,args) in [
                ("owner-mute","XmppChatMgr","GMMute",mute(&room_name,owner.id,60)),
                ("owner-unmute","XmppChatMgr","GMUnmute",unmute(&room_name,owner.id)),
                ("owner-poke","mailMgr","PokePlayerAboutChatMsgGm",poke(&room_name,owner.id))] {
                invoke(&mut capture,c,id,service,method,args).await;
            }
            g.change_session(vec![("charid",Value::None)]);
            for (id,service,method,args) in [
                ("unselected-mute","XmppChatMgr","GMMute",mute(&room_name,owner.id,60)),
                ("unselected-unmute","XmppChatMgr","GMUnmute",unmute(&room_name,owner.id)),
                ("unselected-poke","mailMgr","PokePlayerAboutChatMsgGm",poke(&room_name,owner.id))] {
                invoke(&mut capture,&mut g,id,service,method,args).await;
            }
            g.change_session(vec![("charid",Value::Int(gm.id))]);
            for (id,args) in [("zero-duration",mute(&room_name,owner.id,0)),("overflow-duration",mute(&room_name,owner.id,i64::MAX)),
                ("unknown-room",mute("unknown_gm_fixture",owner.id,60)),
                ("local-room",mute(&format!("local_{}",owner.id),owner.id,60)),
                ("invalid-target",mute(&room_name,0,60))] {
                invoke(&mut capture,&mut g,id,"XmppChatMgr","GMMute",args).await;
            }
            assert_eq!(test_db.query_one("SELECT count(*) AS count FROM game.chat_gm_mutes WHERE character_id=$1",&[&owner.id]).await.unwrap().get::<_,i64>("count"),0);
            assert!(c.outbox.iter().all(|p| !format!("{:?}",p.destination).contains("OnCharacterPokedByGM")));
            for (index,name) in [room_name.clone(),private.clone(),"help_zh".into(),format!("corp_{corp}"),format!("alliance_{alliance}"),format!("fleet_{}",owner.id)].iter().enumerate() {
                if index > 0 {
                    assert!(presence(&mut owner_socket,&format!("{name}@conference.chat.test"),owner.id,&format!("join-{index}")).await.contains("code='110'"));
                }
                invoke(&mut capture,&mut g,&format!("mute-{index}"),"XmppChatMgr","GMMute",mute(name,owner.id,60)).await;
                assert_eq!(authority::admit(&test_db,test_world.sde(),&owner_session,name).await.unwrap().unwrap().role,"visitor");
                let outsider = test_world.online_session(absent.id).unwrap();
                if name.starts_with("corp_") || name.starts_with("alliance_") {
                    assert!(authority::admit(&test_db,test_world.sde(),&outsider,name).await.unwrap().is_none());
                }
            }
            owner_socket.write_all(format!("<message id='gm-muted' to='{room}' type='groupchat'><body>forbidden-speaking</body></message>").as_bytes()).await.unwrap();
            assert!(stanza(&mut owner_socket,"id='gm-muted'").await.contains("type='error'"));
        } else if scenario == "gm_unmute" {
            invoke(&mut capture,o.as_mut().unwrap(),"owner-unmute","XmppChatMgr","GMUnmute",unmute(&room_name,owner.id)).await;
            invoke(&mut capture,&mut g,"initial","XmppChatMgr","GMMute",mute(&room_name,owner.id,1)).await;
            let row = test_db.query_one("SELECT job_id,kind,due_at,payload FROM game.jobs WHERE job_id=$1",&[&format!("chat-restriction:gm-mute:{room_name}:{}",owner.id)]).await.unwrap();
            let stale = Job {id:row.get("job_id"),kind:row.get("kind"),due_at:row.get("due_at"),payload:row.get("payload")};
            invoke(&mut capture,&mut g,"extend","XmppChatMgr","GMMute",mute(&room_name,owner.id,120)).await;
            // Wait beyond the genuine original one-second deadline, not the extension.
            tokio::time::sleep(Duration::from_secs(2)).await;
            expiry::handle(test_db.clone(),test_world.clone(),stale).await.unwrap();
            assert_eq!(authority::admit(&test_db,test_world.sde(),&owner_session,&room_name).await.unwrap().unwrap().role,"visitor");
            for id in ["remove","remove-again"] { invoke(&mut capture,&mut g,id,"XmppChatMgr","GMUnmute",unmute(&room_name,owner.id)).await; }
            let c = o.as_mut().unwrap();
            assert_eq!(authority::admit(&test_db,test_world.sde(),&owner_session,&room_name).await.unwrap().unwrap().role,"moderator");
            authority::set_role(&test_db,&hub,&owner_session,&room_name,absent.id,"visitor").await.unwrap();
            invoke(&mut capture,&mut g,"mute-member","XmppChatMgr","GMMute",mute(&room_name,absent.id,60)).await;
            authority::set_role(&test_db,&hub,&owner_session,&room_name,absent.id,"participant").await.unwrap();
            let member = test_world.online_session(absent.id).unwrap();
            assert_eq!(authority::admit(&test_db,test_world.sde(),&member,&room_name).await.unwrap().unwrap().role,"visitor");
            authority::set_role(&test_db,&hub,&owner_session,&room_name,absent.id,"visitor").await.unwrap();
            invoke(&mut capture,&mut g,"unmute-member","XmppChatMgr","GMUnmute",unmute(&room_name,absent.id)).await;
            assert_eq!(authority::admit(&test_db,test_world.sde(),&member,&room_name).await.unwrap().unwrap().role,"visitor");
            authority::set_affiliation(&test_db,&hub,&owner_session,&room_name,absent.id,"outcast").await.unwrap();
            invoke(&mut capture,&mut g,"unmute-banned","XmppChatMgr","GMUnmute",unmute(&room_name,absent.id)).await;
            assert!(authority::admit(&test_db,test_world.sde(),&member,&room_name).await.unwrap().is_none());
            assert!(c.outbox.iter().all(|p| !format!("{:?}",p.destination).contains("OnCharacterPokedByGM")));
        } else {
            for (id,target) in [("offline",offline.id),("absent",absent.id),("online",owner.id)] {
                invoke(&mut capture,&mut g,id,"mailMgr","PokePlayerAboutChatMsgGm",poke(&room_name,target)).await;
            }
            let bytes = tokio::time::timeout(Duration::from_secs(5),async {
                loop {
                    let frame = infinity_wire::framing::read_frame(&mut owner_peer).await.unwrap().unwrap();
                    let packet = infinity_wire::macho::Packet::from_value(&marshal::loads(&frame.payload).unwrap()).unwrap();
                    if let infinity_wire::macho::Address::Broadcast {broadcast_id,..} = packet.destination {
                        if broadcast_id.as_text().as_deref() == Some("OnCharacterPokedByGM") { break frame.payload; }
                    }
                }
            }).await.unwrap();
            capture.notification("online",owner.id,receiver,&bytes);
            // Fence XMPP processing too: the online decision came from a genuine occupant.
            assert!(iq_request(&mut owner_socket,"fence","chat.test","get","<ping xmlns='urn:xmpp:ping'/>").await.contains("type='result'"));
            assert!(g.outbox.iter().all(|p| !format!("{:?}",p.destination).contains("OnCharacterPokedByGM")));
            assert!(gm_probe.try_recv().is_err(), "poke must not notify its GM caller");
            assert!(other_probe.try_recv().is_err(), "poke must not notify another online pilot");
        }
        capture.finish();
    }).await;
    let recipient_result = if let Some(run) = recipient_run {
        Some(tokio::time::timeout(Duration::from_secs(10),run).await)
    } else { None };
    // Precise fixture cleanup runs after assertion panics as well as successful scenarios.
    let ids = vec![gm.id,owner.id,absent.id,offline.id];
    db.execute("DELETE FROM game.jobs WHERE kind=$1 AND (payload::jsonb->>'character')::bigint=ANY($2)",&[&expiry::KIND,&ids]).await.unwrap();
    db.execute("DELETE FROM game.chat_gm_mutes WHERE character_id=ANY($1)",&[&ids]).await.unwrap();
    fixture::cleanup_organization(&db,corp,alliance).await;
    fixture::cleanup(&db,&[gm,owner,absent,offline]).await;
    if let Some(result) = recipient_result { result.unwrap().unwrap().unwrap(); }
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn gm_mute() { run("gm_mute").await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn gm_unmute() { run("gm_unmute").await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn gm_poke() { run("gm_poke").await; }
