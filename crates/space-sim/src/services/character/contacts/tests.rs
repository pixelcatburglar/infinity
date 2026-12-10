use super::*;
use infinity_storage::dao::characters::contacts as dao;
use crate::db::outbox::Outbox;
use infinity_service::call::CallError;
/// Client notificationconst.py: notificationTypeContactAdd and notificationTypeContactEdit.
const CONTACT_ADD: i32 = 89;
const CONTACT_EDIT: i32 = 90;


#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL"]
async fn persistence_independent_blocks_and_transaction_rollback() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let me = -infinity_core::time::filetime_now();
    let target = me + 1;
    let other = me + 2;
    let dispatch_called = AtomicBool::new(false);
    let failed: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
        dao::upsert(tx, me, target, 4.0, true).await.map_err(db_err)?;
        infinity_service::notifications::post(tx, outbox, target, 89, 9, me, &serde_json::json!({"level": 4.0, "message": "\"\n\u{4e2d}\u{6587}"}).to_string()).await?;
        Err(infinity_service::call::notify_error(infinity_core::messages::contacts::INVALID))
    }), |(), _| async { dispatch_called.store(true, Ordering::SeqCst); Ok(()) }).await;
    assert!(failed.is_err());
    assert!(!dispatch_called.load(Ordering::SeqCst));
    assert!(dao::list(&db, me).await.unwrap().is_empty());
    assert!(db.query("SELECT notification_id FROM game.notifications WHERE receiver_id=$1 AND sender_id=$2", &[&target, &me]).await.unwrap().is_empty());
    let committed: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
        dao::upsert(tx, me, target, 4.0, true).await.map_err(db_err)?;
        infinity_service::notifications::post(tx, outbox, target, 89, 9, me, &serde_json::json!({"level": 4.0, "message": "\"\n\u{4e2d}\u{6587}"}).to_string()).await?;
        Ok(())
    }), |(), outbox| async move { assert_eq!(outbox.into_entries().len(), 1); Ok(()) }).await;
    assert!(committed.is_ok());
    let rows = dao::list(&db, me).await.unwrap();
    assert_eq!((rows[0].contact_id, rows[0].relationship, rows[0].in_watchlist), (target, 4.0, true));
    let notices = db.query("SELECT data FROM game.notifications WHERE receiver_id=$1 AND sender_id=$2", &[&target, &me]).await.unwrap();
    let data: String = notices[0].get("data");
    assert_eq!(serde_json::from_str::<serde_json::Value>(&data).unwrap()["message"], "\"\n中文");
    dao::upsert(&db, me, target, -3.0, false).await.unwrap();
    let rows = dao::set_blocked(&db, me, &[target, other], true).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].relationship, -3.0);
    assert_eq!(dao::blocked(&db, me).await.unwrap().len(), 2);
    dao::delete(&db, me, &[target]).await.unwrap();
    assert_eq!(dao::blocked(&db, me).await.unwrap().len(), 2);
    dao::upsert(&db, me, target, 1.0, true).await.unwrap();
    dao::set_blocked(&db, me, &[target, other], false).await.unwrap();
    assert_eq!(dao::list(&db, me).await.unwrap().len(), 1);
    assert!(dao::blocked(&db, me).await.unwrap().is_empty());
    dao::delete(&db, me, &[target]).await.unwrap();
    db.execute("DELETE FROM game.notifications WHERE receiver_id=$1 AND sender_id=$2", &[&target, &me]).await.unwrap();
}

async fn char_call(client: &mut Client, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::Dict(vec![]);
    let call = infinity_service::call::Call { request: None, service: "charMgr", method, args, kwargs: &kwargs, bound: false, bind_params: None };
    super::dispatch(client, &call).await.expect("charMgr method")
}

fn initial_rows(value: Value) -> Vec<(i64, bool)> {
    let Value::Reduce { data, .. } = value else { panic!("expected CRowset") };
    let parts = data.items().unwrap();
    let args = parts[1].items().unwrap();
    let descriptor = marshal::DbRowDescriptor::from_value(&args[0]).unwrap();
    args[1].items().unwrap().iter().map(|row| {
        let Some(Value::Int(id)) = descriptor.get(row, "contactID") else { panic!("contact ID") };
        let Some(Value::Bool(online)) = descriptor.get(row, "online") else { panic!("online status") };
        (id, online)
    }).collect()
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn service_contacts_and_presence() {
    use crate::{handshake::Login, space::World, services::online_status};
    use infinity_wire::conn::Conn;
    use std::sync::Arc;
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let now = infinity_core::time::filetime_now();
    let account = -now;
    let name = format!("contacts-test-{now}");
    let password: Vec<u8> = Vec::new();
    db.execute("INSERT INTO game.accounts (user_id,user_name,password_hash,role) VALUES ($1,$2,$3,0)", &[&account, &name, &password]).await.unwrap();
    let mut characters = [0_i64; 4];
    let mut agent = 0_i64;
    let scenario = crate::tests::catch_scenario(async {
    for (id, suffix) in characters.iter_mut().zip(["owner", "target", "other", "nonwatcher"]) {
        *id = db.query_one("INSERT INTO game.characters (user_id,name,race_id,bloodline_id,gender_id,corporation_id,balance) VALUES ($1,$2,1,1,1,$3,0) RETURNING character_id", &[&account, &format!("{name}-{suffix}"), &account]).await.unwrap().get("character_id");
    }
    let [owner, target, other, nonwatcher] = characters;
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    agent = sde.characters.npc_characters().find(|npc| crate::services::missions::agent(npc.character_id).is_some()).expect("retail agent in SDE").character_id;
    let nonagent = sde.characters.npc_characters().find(|npc| crate::services::missions::agent(npc.character_id).is_none()).expect("non-agent NPC in SDE").character_id;
    let world = World::new(db.clone(), sde.clone(), 0);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let _peer = tokio::net::TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (stream, address) = listener.accept().await.unwrap();
    let mut client = Client::new(Conn::new(stream, address), Arc::new(infinity_config::Config::default()), db.clone(), sde,
        crate::chat::Hub::new("localhost", db.clone(), world.clone()), world.clone(),
        Login { user_id: account, user_name: name, role: 0, client_id: 1, session_id: 1, language_id: "EN".into() });
    client.session.apply(vec![("charid", Value::Int(owner))]);
    let (owner_tx, mut owner_rx) = tokio::sync::mpsc::unbounded_channel();
    let (target_tx, mut target_rx) = tokio::sync::mpsc::unbounded_channel();
    let (nonwatcher_tx, mut nonwatcher_rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(owner, owner_tx);
    world.register_pilot(nonwatcher, nonwatcher_tx);
    assert!(char_call(&mut client, "AddContact", &[Value::Int(agent)]).await.is_ok());
    assert_eq!(owner_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    assert!(char_call(&mut client, "AddContact", &[Value::Int(nonagent)]).await.is_err());
    assert!(owner_rx.try_recv().is_err());
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE subject_character_id=$1 AND kind='ContactAdded'", &[&owner]).await.unwrap().get::<_, i64>("n"), 0);
    assert!(char_call(&mut client, "AddContact", &[Value::Int(target), Value::Float(5.0), Value::Bool(true), Value::Bool(true), Value::unicode("hello\n中文")]).await.is_ok());
    assert_eq!(owner_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE subject_character_id=$1 AND kind='ContactAdded'", &[&owner]).await.unwrap().get::<_, i64>("n"), 1);
    assert!(char_call(&mut client, "AddContact", &[Value::Int(target), Value::Float(5.0), Value::Bool(true), Value::Bool(false), Value::None]).await.is_ok());
    assert_eq!(owner_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE subject_character_id=$1 AND kind='ContactAdded'", &[&owner]).await.unwrap().get::<_, i64>("n"), 1);
    let row = db.query_one("SELECT type_id,data FROM game.notifications WHERE receiver_id=$1 AND sender_id=$2", &[&target, &owner]).await.unwrap();
    assert_eq!(row.get::<_, i32>("type_id"), CONTACT_ADD);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&row.get::<_, String>("data")).unwrap()["message"], "hello\n中文");
    let list = char_call(&mut client, "GetContactList", &[]).await.ok().unwrap();
    let Value::Instance(_, state) = list else { panic!("expected KeyVal") };
    let Value::Instance(_, addresses) = state.get("addresses").unwrap() else { panic!("expected address rowset") };
    let lines = addresses.get("lines").unwrap().items().unwrap();
    assert!(lines.iter().any(|line| line.items().unwrap()[0] == Value::Int(agent)));
    assert!(lines.iter().any(|line| line.items().unwrap()[0] == Value::Int(target)));
    assert!(!lines.iter().any(|line| line.items().unwrap()[0] == Value::Int(nonagent)));

    client.session.apply(vec![("charid", Value::Int(nonwatcher))]);
    assert!(char_call(&mut client, "AddContact", &[Value::Int(target), Value::Float(0.0), Value::Bool(false), Value::Bool(false), Value::None]).await.is_ok());
    assert_eq!(nonwatcher_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    let kwargs = Value::Dict(vec![]);
    let call = infinity_service::call::Call { request: None, service: "onlineStatus", method: "GetInitialState", args: &[], kwargs: &kwargs, bound: false, bind_params: None };
    assert_eq!(initial_rows(online_status::dispatch(&client, &call).await.unwrap().ok().unwrap()), vec![(target, false)]);
    client.session.apply(vec![("charid", Value::Int(owner))]);
    let offline = initial_rows(online_status::dispatch(&client, &call).await.unwrap().ok().unwrap());
    assert!(offline.contains(&(target, false)));
    assert!(offline.contains(&(agent, false)));
    world.register_pilot(target, target_tx);
    let online = initial_rows(online_status::dispatch(&client, &call).await.unwrap().ok().unwrap());
    assert!(online.contains(&(target, true)));
    assert!(online.contains(&(agent, false)));
    client.session.apply(vec![("charid", Value::Int(nonwatcher))]);
    assert_eq!(initial_rows(online_status::dispatch(&client, &call).await.unwrap().ok().unwrap()), vec![(target, true)]);
    client.session.apply(vec![("charid", Value::Int(owner))]);
    online_status::presence_changed(&db, &world, target, true).await;
    let event = owner_rx.try_recv().unwrap();
    assert_eq!((event.0.as_str(), event.1), ("OnContactLoggedOn", vec![Value::Int(target)]));
    assert!(nonwatcher_rx.try_recv().is_err());

    assert!(char_call(&mut client, "EditContact", &[Value::Int(target), Value::Float(-2.0), Value::Bool(true), Value::Bool(true), Value::unicode("edited")]).await.is_ok());
    assert_eq!(target_rx.try_recv().unwrap().0, "OnNotificationReceived");
    assert_eq!(owner_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    assert_eq!(db.query_one("SELECT count(*) AS n FROM game.progress_events WHERE subject_character_id=$1 AND kind='ContactAdded'", &[&owner]).await.unwrap().get::<_, i64>("n"), 1);
    world.unregister_pilot_generation(target, None);
    assert!(!world.is_online(target));
    online_status::presence_changed(&db, &world, target, false).await;
    let event = owner_rx.try_recv().unwrap();
    assert_eq!((event.0.as_str(), event.1), ("OnContactLoggedOff", vec![Value::Int(target)]));
    assert!(nonwatcher_rx.try_recv().is_err());
    assert!(char_call(&mut client, "EditContactsRelationshipID", &[Value::list([Value::Int(target)]), Value::Float(3.0)]).await.is_ok());
    let update = owner_rx.try_recv().unwrap();
    assert_eq!(update.1, vec![Value::list([Value::Int(target)]), Value::Float(3.0), Value::None]);
    assert!(char_call(&mut client, "BlockOwners", &[Value::list([Value::Int(target), Value::Int(other)])]).await.is_ok());
    let update = owner_rx.try_recv().unwrap();
    assert_eq!(update.1[0], Value::list([Value::Int(target)]));
    assert!(owner_rx.try_recv().is_err());
    assert!(char_call(&mut client, "DeleteContacts", &[Value::list([Value::Int(target)])]).await.is_ok());
    assert_eq!(owner_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    assert_eq!(dao::blocked(&db, owner).await.unwrap().len(), 2);
    assert!(char_call(&mut client, "AddContact", &[Value::Int(target), Value::Float(1.0), Value::Bool(false), Value::Bool(false), Value::None]).await.is_ok());
    assert_eq!(owner_rx.try_recv().unwrap().0, "OnPersonalContactsUpdated");
    assert!(char_call(&mut client, "UnblockOwners", &[Value::list([Value::Int(target), Value::Int(other)])]).await.is_ok());
    assert!(dao::blocked(&db, owner).await.unwrap().is_empty());
    assert!(dao::list(&db, owner).await.unwrap().iter().any(|row| row.contact_id == target));
    let notices = db.query("SELECT type_id FROM game.notifications WHERE receiver_id=$1 AND sender_id=$2 ORDER BY notification_id", &[&target, &owner]).await.unwrap();
    assert_eq!(notices.iter().map(|r| r.get::<_, i32>("type_id")).collect::<Vec<_>>(), vec![CONTACT_ADD, CONTACT_EDIT]);
    }).await;
    let [owner, target, _, nonwatcher] = characters;
    dao::delete(&db, owner, &[agent, target]).await.unwrap();
    dao::delete(&db, nonwatcher, &[target]).await.unwrap();
    db.execute("DELETE FROM game.notifications WHERE receiver_id=$1 AND sender_id=$2", &[&target, &owner]).await.unwrap();
    db.execute("DELETE FROM game.characters WHERE user_id=$1", &[&account]).await.unwrap();
    db.execute("DELETE FROM game.accounts WHERE user_id=$1", &[&account]).await.unwrap();
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}

#[path = "labels.rs"]
mod labels;
