//! Real `CmdAbandonLoot` mixed-persistence player flow. The independent oracle
//! is frozen before the first RPC; actual slim payloads are decoded from the
//! observer's normal Destiny stream, not synthesized from post-action state.
use super::super::*;
use crate::services::tests::{fixture, journal::{self, Capture, scalar}};
use crate::space::SceneDelivery;
use crate::space::system::npc_wrecks::{NpcWreckAccess, NpcWreckLookup};
use infinity_core::consts::{CATEGORY_SHIP, GROUP_WRECK};
use infinity_storage::dao::items::{creation, transfers};
use serde_json::{json, Value as Json};

const EXACT: &str = "services::crimewatch::loot::tests::mixed_batch::mixed_batch_abandon_is_atomic";

struct Scene {
    client: crate::client::Client,
    _peer: tokio::net::TcpStream,
    actor: fixture::Fixture,
    stranger: fixture::Fixture,
    system: i64,
    ship: i64,
    transient: i64,
    durable: Vec<i64>,
    children: Vec<i64>,
    wreck_type: i32,
    rx: tokio::sync::mpsc::UnboundedReceiver<SceneDelivery>,
}
impl Scene {
    async fn new() -> Self {
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let actor = fixture::create(&db).await.unwrap();
        let stranger = fixture::create(&db).await.unwrap();
        let (mut client, peer) = crate::services::tests::client(db.clone(), actor.character).await;
        let system = sde.map.systems().find(|row| row.security.is_some_and(|value| value >= 0.95)).unwrap().solar_system_id;
        let ship_type = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP) && ty.published == Some(true)).unwrap().type_id;
        let wreck_type = sde.types.iter().find(|ty| ty.group_id == Some(GROUP_WRECK)).unwrap().type_id;
        let loot_type = sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_MODULE)
            && ty.published == Some(true)).unwrap().type_id;
        let ship = creation::positioned(&db, ship_type, actor.character, system, [0.0; 3]).await.unwrap();
        infinity_storage::dao::characters::selection::set_ship(&db, actor.character, ship).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2 WHERE character_id=$1", &[&actor.character, &system]).await.unwrap();
        client.session.apply(vec![("corpid", Value::Int(1)), ("shipid", Value::Int(ship)),
            ("stationid", Value::None), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system))]);
        client.world.system(system).await.unwrap();
        {
            let cold = crate::services::crimewatch::law::LawCold::acquire(&client.world).await;
            let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: ship_type,
                owner_id: actor.character, corporation_id: 1, alliance_id: -1, pos: [0.0; 3] };
            let mut prepared = crate::services::ship::balls::piloted(&db, sde.clone(), &row, actor.character, 0.0).await.unwrap();
            crate::services::ship::balls::bind_law(&mut prepared, &client.world, &cold).await.unwrap();
            client.world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        }
        fixture::park_clear_for_depot(&client.world, &sde, system, ship).await;
        let position = client.world.with(system, move |s| s.sample_position(ship).unwrap()).await.unwrap();
        client.world.register_pilot(actor.character, client.notify_tx.clone());
        client.world.set_online_session(actor.character, infinity_core::session::OnlineSession::from_session(&client.session));
        let owner = actor.character;
        let transient = client.world.with(system, move |s|
            s.npc_wreck_spawn(wreck_type, owner, 0, position, 100.0, None, vec![(loot_type, 3)]))
            .await.unwrap().expect("cold-loaded NPC ID block");
        let mut durable = Vec::new();
        let mut children = Vec::new();
        for owner in [actor.character, actor.character, stranger.character] {
            let root = creation::positioned(&db, wreck_type, owner, system, position).await.unwrap();
            let rights = LootRights { owner, corporation: None, fleet: None, abandoned: false };
            dao::insert(&db, root, &rights).await.unwrap();
            children.push(transfers::insert(&db, loot_type, owner, root, 0, 3).await.unwrap());
            client.world.with(system, move |s| {
                let mut ball = crate::services::combat::groups_health::wreck::debris_ball(root, wreck_type,
                    owner, 1, position, 100.0, None, false, s.now_ms());
                ball.slim.push(("lootRights", rights_value(&rights)));
                s.add_ship(ball);
            }).await.unwrap();
            durable.push(root);
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        client.world.observe(system, actor.character, ship, tx).await.unwrap();
        let mut scene = Self { client, _peer: peer, actor, stranger, system, ship, transient, durable, children, wreck_type, rx };
        scene.slim_changes().await;
        let roots = [scene.durable[0], scene.durable[1], scene.durable[2], transient];
        assert!(scene.client.world.with(system, move |s| roots.iter().all(|&id| s.visible_to(owner, id))).await.unwrap(),
            "every fixture loot root must remain in the pilot's scene");
        scene
    }

    // The general observer decoders are private to other test domains. Decode
    // the existing immutable Destiny payload rather than copying their fixture.
    async fn slim_changes(&mut self) -> Vec<Vec<Value>> {
        assert!(self.client.world.after(self.system, 1100).await);
        let mut changes = Vec::new();
        while let Ok(delivery) = self.rx.try_recv() {
            if let SceneDelivery::Destiny(batch) = delivery {
                for payload in batch.payloads(false) {
                    let value = marshal::loads(payload.as_bytes().unwrap()).unwrap();
                    let events = value.items().unwrap()[1].items().unwrap()[0].items().unwrap();
                    for event in events {
                        let call = event.items().unwrap()[1].items().unwrap();
                        if call[0].as_text().as_deref() == Some("OnSlimItemChange") {
                            changes.push(call[1].items().unwrap().to_vec());
                        }
                    }
                }
            }
        }
        changes
    }

    async fn state(&self) -> Json {
        let transient = self.transient;
        let actor = self.client.world.with(self.system, move |s| {
            match s.npc_wreck_recovery_view(&NpcWreckAccess::GmCleanup { character: 1 }, transient) {
                NpcWreckLookup::Ready(view) => json!({"root":view.root.item_id,"owner":view.root.owner_id,
                    "abandoned":view.rights.abandoned,"contents":view.items.iter().map(|item|
                        json!([item.item_id,item.type_id,item.owner_id,item.location_id,item.quantity])).collect::<Vec<_>>() }),
                _ => panic!("unclaimed transient root must remain readable"),
            }
        }).await.unwrap();
        let mut durable = Vec::new();
        for &id in &self.durable {
            let root = dao::root(&self.client.db, id).await.unwrap().unwrap();
            let rights = root.rights.unwrap();
            durable.push(json!({"root":id,"owner":root.owner_id,"abandoned":rights.rights.abandoned,"revision":rights.revision}));
        }
        let mut contents = Vec::new();
        for &id in &self.children {
            let item = infinity_storage::dao::items::loading::load_items(&self.client.db,
                infinity_storage::dao::items::loading::ItemQuery::Id(id)).await.unwrap().pop().unwrap();
            contents.push(json!([item.item_id,item.type_id,item.owner_id,item.location_id,item.quantity]));
        }
        json!({"transient":actor,"durable":durable,"contents":contents})
    }

    async fn cleanup(self) {
        self.client.world.unobserve(self.actor.character);
        self.client.world.unregister_pilot_generation(self.actor.character, None);
        for id in self.durable.iter().copied().chain([self.transient,self.ship]) {
            self.client.world.remove_ball(self.system, id).await;
        }
        fixture::cleanup(&self.client.db, self.stranger).await.unwrap();
        fixture::cleanup(&self.client.db, self.actor).await.unwrap();
    }
}

fn tuple(items: Vec<Json>) -> Json { json!({"type":"tuple","items":items}) }
fn slim_expected(root: i64, owner: i64, kind: i32) -> Json {
    tuple(vec![scalar("int",json!(root)), json!({"type":"slim-item","fields":[
        ["itemID",scalar("int",json!(root))], ["ownerID",scalar("int",json!(owner))],
        ["typeID",scalar("int",json!(kind))], ["isEmpty",scalar("bool",json!(false))],
        ["lootRights",tuple(vec![scalar("int",json!(owner)),json!({"type":"none"}),json!({"type":"none"}),scalar("bool",json!(true))])]
    ]})])
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn mixed_batch_abandon_is_atomic() {
    let mut f = Scene::new().await;
    let outcome = crate::tests::catch_scenario(async {
        let before = f.state().await;
        let mut after = before.clone();
        after["transient"]["abandoned"] = json!(true);
        for root in after["durable"].as_array_mut().unwrap().iter_mut().take(2) {
            root["abandoned"] = json!(true); root["revision"] = json!(1);
        }
        let denied_ids = [f.transient, f.durable[0], f.durable[2], f.transient];
        let allowed_ids = [f.durable[1], f.transient, f.durable[0], f.transient];
        let mut plan = Vec::new();
        let refusal = json!({"type":"error","message":messages::MSG_CUSTOM_NOTIFY,"params":{"type":"dict","items":[
            [scalar("text",json!("notify")),scalar("unicode",json!(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))]]}});
        journal::plan_call(&mut plan,"refused",f.actor.character,"beyonce","CmdAbandonLoot",json!([denied_ids]),refusal);
        plan.push(json!({"id":"unchanged","kind":"state","observed":{"inventory":before,"slim_count":0}}));
        journal::plan_call(&mut plan,"accepted",f.actor.character,"beyonce","CmdAbandonLoot",json!([allowed_ids]),json!({"type":"none"}));
        let roots = [f.transient, f.durable[0], f.durable[1]];
        for (index, root) in roots.iter().enumerate() {
            plan.push(json!({"id":format!("slim-{index}"),"kind":"notification","stream":f.actor.character.to_string(),
                "service":"OnSlimItemChange","expected":slim_expected(*root,f.actor.character,f.wreck_type)}));
        }
        plan.push(json!({"id":"committed","kind":"state","observed":after}));
        journal::plan_call(&mut plan,"repeat",f.actor.character,"beyonce","CmdAbandonLoot",json!([allowed_ids]),json!({"type":"none"}));
        plan.push(json!({"id":"idempotent","kind":"state","observed":{"inventory":after,"slim_count":0}}));
        let mut capture = Capture::freeze(journal::AUTO_COMPRESSION_CRATES,"mixed-loot-abandon",EXACT,plan);
        let args = [Value::list(denied_ids.into_iter().map(Value::Int))];
        let refused = capture.call(&mut f.client,"refused","beyonce","CmdAbandonLoot",&args,None).await;
        assert!(matches!(refused, Err(CallError::User { ref msg, ref dict }) if msg == messages::MSG_CUSTOM_NOTIFY
            && dict.iter().any(|(key,value)| key == "notify" && value.as_text().as_deref() == Some(messages::ITEM_NOT_AT_ORIGINAL_LOCATION))));
        let notices = f.slim_changes().await;
        assert!(notices.is_empty(),"refused durable authority publishes no transient or durable slim");
        capture.state("unchanged",json!({"inventory":f.state().await,"slim_count":notices.len()}));
        let args = [Value::list(allowed_ids.into_iter().map(Value::Int))];
        assert_eq!(capture.call(&mut f.client,"accepted","beyonce","CmdAbandonLoot",&args,None).await.unwrap(),Value::None);
        let notices = f.slim_changes().await;
        assert_eq!(notices.len(),roots.len(),"one slim per distinct changed root");
        for (index, root) in roots.iter().enumerate() {
            let args = notices.iter().find(|args| args[0].as_int() == Some(*root)).unwrap();
            assert_eq!(args.len(),2);
            let Value::Instance(_, state) = &args[1] else { panic!("slim instance"); };
            let Value::Dict(dict) = state.as_ref() else { panic!("slim state"); };
            assert_eq!(dict.iter().find(|(key,_)| key.as_text().as_deref() == Some("lootRights")).unwrap().1,
                Value::tuple([Value::Int(f.actor.character),Value::None,Value::None,Value::Bool(true)]));
            capture.notification(&format!("slim-{index}"),f.actor.character,"OnSlimItemChange",args);
        }
        capture.state("committed",f.state().await);
        capture.call(&mut f.client,"repeat","beyonce","CmdAbandonLoot",&args,None).await.unwrap();
        let notices = f.slim_changes().await;
        assert!(notices.is_empty(),"an already-abandoned batch is silent");
        capture.state("idempotent",json!({"inventory":f.state().await,"slim_count":notices.len()}));
        capture.finish();
    }).await;
    f.cleanup().await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
