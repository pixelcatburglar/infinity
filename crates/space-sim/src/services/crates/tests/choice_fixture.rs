//! Real docked crate consumers share startup SDE, authenticated dispatch and fixture cleanup.
//! Mirrors crate_controller, inventory and store clients; no alternate asset engine is used.
use super::*;
use crate::{client::Client, db::Db};
use infinity_core::consts::{FLAG_HANGAR, ROLE_GML};
use infinity_service::call::RequestKey;
use infinity_storage::dao::items::{crates as receipts, soul_bound};

pub(super) struct Scene {
    pub db: Db,
    pub actor: fixture::Fixture,
    pub client: Client,
    pub station: i64,
    pub ship: i64,
    pub peer: tokio::net::TcpStream,
    notices: tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,
    pub ids: Vec<i64>,
}
impl Scene {
    pub async fn new() -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let actor = fixture::create(&db).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let station = sde.map.stations().find(|s| s.solar_system_id.is_some()).unwrap().station_id;
        // SDE Rifter: an explicit fixture hull with real turret slots for booster dogma.
        const FIXTURE_FRIGATE: i32=587;
        let ship = infinity_storage::dao::items::creation::rookie_ship(&db, FIXTURE_FRIGATE, actor.character, station, FLAG_HANGAR).await.unwrap();
        infinity_storage::dao::items::ship_assembly::begin_new(&db,&[ship]).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=$2, home_station_id=$2, ship_id=$3 WHERE character_id=$1", &[&actor.character, &station, &ship]).await.unwrap();
        let (mut client, peer) = crate::services::tests::client(db.clone(), actor.character).await;
        client.login.user_id = actor.account;
        client.login.role = ROLE_GML;
        client.session.apply(vec![("userid",Value::Int(actor.account)),("role",Value::Int(ROLE_GML)),("stationid", Value::Int(station)), ("shipid", Value::Int(ship))]);
        let (sender,notices)=tokio::sync::mpsc::unbounded_channel();
        client.notify_tx=sender.clone();
        client.world.register_pilot(actor.character,sender);
        Self { db, actor, client, station, ship, peer, notices, ids:vec![ship] }
    }
    pub fn key(&self, call_id: i64) -> RequestKey { RequestKey { session_id: self.client.session.sid, call_id } }
    pub fn hangar(&self) -> Value {
        Value::tuple([Value::Int(self.station), Value::Int(crate::services::inventory::CONTAINER_HANGAR), Value::Int(self.actor.character)])
    }
    pub fn notifications(&mut self) -> Vec<(String,Vec<Value>)> {
        let mut result=super::choice_capture::notifications(&self.client);
        while let Ok((event,args))=self.notices.try_recv() {
            // The real client loop consumes brain refresh internally, not as a scatter event.
            if event!=crate::client::BRAIN_REFRESH { result.push((event,args)); }
        }
        result
    }
    pub fn clear_notifications(&mut self) {
        self.client.outbox.clear();
        while self.notices.try_recv().is_ok() {}
    }
    pub async fn gm(&mut self, ty: i32, quantity: i64) -> i64 {
        invoke(&mut self.client, "slash", "SlashCmd", &[Value::str(format!("/create {ty} {quantity}"))], None, None).await.unwrap();
        let rows = load_items(&self.db, ItemQuery::Owner(self.actor.character)).await.unwrap();
        let item = rows.iter().filter(|i| i.type_id == ty && i.location_id == self.station && i.quantity == quantity).max_by_key(|i| i.item_id).unwrap().item_id;
        self.ids.push(item);
        self.clear_notifications();
        item
    }
    /// A genuinely priced choice offer is purchased and redeemed when present.
    /// With no offer, prove zero-debit refusal; callers use the real current login producer.
    pub async fn paid(&mut self) -> Option<i64> {
        let catalogue = infinity_economy::store::catalogue::catalogue(&self.client.sde, &self.client.cfg.server.boot_region).unwrap();
        let offer = catalogue.offers.into_iter().find(|o| !o.daily && self.client.sde.crates.get(o.type_id).is_some_and(|d| d.choices().is_ok_and(|c| !c.is_empty())));
        let Some(offer)=offer else {
            eprintln!("actual startup catalogue has no priced complete choice offer; direct purchase must refuse without debit, not paid-choice success");
            let before=infinity_storage::dao::accounts::balances::plex_balance(&self.db,self.actor.account).await.unwrap();
            let name=format!("unpriced-choice-{}",self.actor.character);
            let mut capture=super::choice_capture::Capture::freeze(&name,vec![
                super::choice_capture::expected(&format!("{name}.request"),"request","storeManager","buy_offer",serde_json::json!([[72409,"PLX",1],{}])),
                super::choice_capture::expected(&format!("{name}.response"),"response","storeManager","buy_offer",serde_json::json!(false)),
            ]);
            assert_eq!(capture.call(&name,self,"storeManager","buy_offer",&[Value::Int(72409),Value::str("PLX"),Value::Int(1)],None,None).await.unwrap(),Value::Bool(false));
            capture.finish();
            assert_eq!(infinity_storage::dao::accounts::balances::plex_balance(&self.db,self.actor.account).await.unwrap(),before);
            assert_eq!(fixture::store_purchase_count(&self.db,self.actor.account,72409).await.unwrap(),0);
            assert!(infinity_storage::dao::store::purchases::tokens(&self.db,self.actor.account).await.unwrap().is_empty());
            return None;
        };
        eprintln!("actual priced choice offer={} type={} price={} quantity={}",offer.id,offer.type_id,offer.price,offer.quantity);
        invoke(&mut self.client, "slash", "SlashCmd", &[Value::str(format!("/setplex {}", offer.price))], None, None).await.unwrap();
        let before = infinity_storage::dao::accounts::balances::plex_balance(&self.db, self.actor.account).await.unwrap();
        assert_eq!(invoke(&mut self.client, "storeManager", "buy_offer", &[Value::Int(offer.id), Value::str("PLX"), Value::Int(1)], None, None).await.unwrap(), Value::Bool(true));
        assert_eq!(infinity_storage::dao::accounts::balances::plex_balance(&self.db, self.actor.account).await.unwrap(), before - offer.price);
        assert_eq!(fixture::store_purchase_count(&self.db, self.actor.account, i32::try_from(offer.id).unwrap()).await.unwrap(), 1);
        let tokens = infinity_storage::dao::store::purchases::tokens(&self.db, self.actor.account).await.unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!((tokens[0].type_id, tokens[0].quantity), (offer.type_id, offer.quantity));
        let args = [Value::list([Value::tuple([Value::Int(tokens[0].token_id), Value::None])]), Value::Int(self.actor.character)];
        let before_claim=load_items(&self.db,ItemQuery::Owner(self.actor.character)).await.unwrap().into_iter().map(|i| i.item_id).collect::<std::collections::BTreeSet<_>>();
        let result = invoke(&mut self.client, "userSvc", "ClaimRedeemTokens", &args, None, None).await.unwrap();
        assert!(result.get("errors").unwrap().items().unwrap().is_empty());
        assert!(infinity_storage::dao::store::purchases::tokens(&self.db, self.actor.account).await.unwrap().is_empty());
        let items = load_items(&self.db, ItemQuery::Owner(self.actor.character)).await.unwrap();
        let id = items.iter().find(|i| i.type_id == offer.type_id && !before_claim.contains(&i.item_id)).unwrap().item_id;
        self.ids.push(id);
        let replay = invoke(&mut self.client, "userSvc", "ClaimRedeemTokens", &args, None, None).await.unwrap();
        assert!(replay.get("itemsCreated").unwrap().items().unwrap().is_empty());
        self.clear_notifications();
        Some(id)
    }
    pub async fn seasonal(&mut self) {
        let campaign=self.client.sde.store.campaign().expect("real startup login campaign");
        let campaign_id=campaign.id;
        let alpha=campaign.alpha[0];
        let omega=campaign.omega[0];
        // Independently frozen from the native campaign's first-day rows, not claim output.
        assert_eq!((campaign_id,alpha,omega),(2376,(57003,1),(94055,1)));
        let grade=infinity_service::subscriptions::current(&self.db,self.actor.account,infinity_core::time::filetime_now()).await.unwrap();
        let mut expected=vec![alpha];
        if grade==infinity_service::subscriptions::OMEGA { expected.push(omega); }
        assert_eq!(invoke(&mut self.client,"seasonalLoginCampaignManager","claim_reward",&[],None,None).await.unwrap(),Value::Bool(true));
        let tokens=infinity_storage::dao::store::purchases::tokens(&self.db,self.actor.account).await.unwrap();
        assert_eq!(tokens.iter().map(|t| (t.type_id,t.quantity)).collect::<Vec<_>>(),expected);
        assert_eq!(infinity_storage::dao::store::rewards::history(&self.db,self.actor.account,campaign_id).await.unwrap().len(),1);
        assert_eq!(invoke(&mut self.client,"seasonalLoginCampaignManager","claim_reward",&[],None,None).await.unwrap(),Value::Bool(false));
        let free_before=infinity_storage::dao::characters::attributes::free_points(&self.db,self.actor.character).await.unwrap();
        let args=[Value::list(tokens.iter().map(|t| Value::tuple([Value::Int(t.token_id),Value::None]))),Value::Int(self.actor.character)];
        let claim=invoke(&mut self.client,"userSvc","ClaimRedeemTokens",&args,None,None).await.unwrap();
        assert!(claim.get("errors").unwrap().items().unwrap().is_empty());
        assert!(infinity_storage::dao::store::purchases::tokens(&self.db,self.actor.account).await.unwrap().is_empty());
        // Native redeem type57003 is 30000 free skill points, not an inventory stack.
        assert_eq!(infinity_storage::dao::characters::attributes::free_points(&self.db,self.actor.character).await.unwrap()-free_before,30000);
        let owned=load_items(&self.db,ItemQuery::Owner(self.actor.character)).await.unwrap();
        self.ids.extend(owned.iter().map(|i| i.item_id));
        assert!(owned.iter().all(|item| item.type_id!=57003),"skill-point token must not materialize as an item");
        let mut quantities=std::collections::BTreeMap::<i32,i64>::new();
        for (ty,count) in expected.into_iter().filter(|(ty,_)| *ty!=57003) { *quantities.entry(ty).or_default()+=count; }
        for (ty,count) in quantities {
            assert_eq!(owned.iter().filter(|i| i.type_id==ty).map(|i| i.quantity).sum::<i64>(),count);
        }
        eprintln!("claimed actual current login campaign {campaign_id}; mandatory choice boxes supplied separately by GM, never backdated");
        self.clear_notifications();
    }
    pub async fn clean(self) {
        let rows = fixture::capture_fixture_rows(&self.db, &[self.actor], &self.ids).await.unwrap();
        self.client.world.unobserve(self.actor.character);
        self.client.world.unregister_pilot_generation(self.actor.character,None);
        crate::scheduler::cancel(&self.db, &format!("{}:{}", infinity_social::skills::completion::KIND, self.actor.character)).await.unwrap();
        self.db.execute("DELETE FROM game.crate_rewards WHERE character_id=$1", &[&self.actor.character]).await.unwrap();
        self.db.execute("DELETE FROM game.skill_history WHERE character_id=$1", &[&self.actor.character]).await.unwrap();
        self.db.execute("DELETE FROM game.login_reward_retro_grants WHERE user_id=$1", &[&self.actor.account]).await.unwrap();
        self.db.execute("DELETE FROM game.login_reward_claims WHERE user_id=$1", &[&self.actor.account]).await.unwrap();
        self.db.execute("DELETE FROM game.redeem_tokens WHERE user_id=$1", &[&self.actor.account]).await.unwrap();
        crate::dao::accounts::plex::tests::cleanup(&self.db, self.actor.account).await;
        fixture::cleanup(&self.db, self.actor).await.unwrap();
        fixture::assert_fixture_removed(&self.db, &rows).await.unwrap();
        assert!(self.db.query("SELECT character_id FROM game.crate_openings WHERE character_id=$1", &[&self.actor.character]).await.unwrap().is_empty());
        drop(self.peer);
    }
}
pub(super) async fn invoke(c: &mut Client, service: &str, method: &str, args: &[Value], bind: Option<&Value>, request: Option<RequestKey>) -> CallResult {
    crate::services::dispatch(c, &Call { service, method, args, kwargs: &Value::Dict(vec![]), bound: bind.is_some(), bind_params: bind, request }).await
}
pub(super) async fn quantity(db: &Db, id: i64) -> i64 {
    load_items(db, ItemQuery::Id(id)).await.unwrap().first().map_or(0, |i| i.quantity)
}
pub(super) async fn bound(db: &Db, id: i64) -> Option<i64> {
    soul_bound::bindings(db, &[id]).await.unwrap().get(&id).copied()
}
pub(super) async fn reward(f: &Scene, key: RequestKey, ty: i32, count: i64, binding: bool) -> (i64, serde_json::Value) {
    let receipt = receipts::lookup_opening(&f.db, f.actor.character, key.session_id, key.call_id).await.unwrap().unwrap();
    assert_eq!(receipt.rewards.len(), 1);
    let (id, actual_type, actual_count) = receipt.rewards[0];
    assert_eq!((actual_type, actual_count), (ty, count));
    let item = load_items(&f.db, ItemQuery::Id(id)).await.unwrap().pop().unwrap();
    assert_eq!((item.type_id, item.quantity, item.owner_id, item.location_id, item.flag_id), (ty, count, f.actor.character, f.station, FLAG_HANGAR));
    assert_eq!(bound(&f.db, id).await, binding.then_some(f.actor.character));
    (id,serde_json::json!({"character_id":f.actor.character,"session_id":key.session_id,"call_id":key.call_id,"source_item_id":receipt.source_item_id,"amount":receipt.amount,"selected":receipt.selected,"reward_item_ids":receipt.rewards.iter().map(|r| r.0).collect::<Vec<_>>(),"reward_type_ids":receipt.rewards.iter().map(|r| r.1).collect::<Vec<_>>(),"reward_quantities":receipt.rewards.iter().map(|r| r.2).collect::<Vec<_>>(),"item":{"item_id":item.item_id,"type_id":item.type_id,"quantity":item.quantity,"owner_id":item.owner_id,"location_id":item.location_id,"flag_id":item.flag_id,"binding_owner":item.binding_owner},"read_at":infinity_core::time::filetime_now()}))
}
pub(super) fn completed(result: std::thread::Result<()>) { if let Err(panic) = result { std::panic::resume_unwind(panic); } }
