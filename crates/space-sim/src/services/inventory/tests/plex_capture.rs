//! Focused real PLEX withdrawal capture at the service boundary.
//! Uses the joint typed-marshal v1 envelope and real selected Macho sessions.
//! Frozen expectations precede dispatch; actual wire and durable state are saved
//! before assertions, including partial failures. No gateway subscription is made.
use crate::{client::Client, db::Db};
use infinity_core::consts::*;
use infinity_service::call::{Call, CallError, CallResult};
use infinity_storage::dao::{accounts::{authentication, plex}, items::loading::ItemQuery, trades};
use marshal::Value;
use serde_json::{json, Value as Json};
use sha2::Digest;
use std::{collections::BTreeMap, io::{Read, Write}, path::PathBuf};

pub(crate) const AUTHORITY: &str = "plexVault.py five arguments; PlayerTrade trade ID and None flag; authored quantities; account ledger and physical custody conservation; cancellation returns physical PLEX only";
pub(crate) fn symbol(kind: &str, call: &str) -> Json { json!({"$":kind,"call_id":call}) }
fn hex(bytes: &[u8]) -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() }
pub(crate) fn project(value: &Value) -> Json {
    match value {
        Value::None => Json::Null, Value::Bool(v) => json!(v), Value::Int(v) => json!(v), Value::Float(v) => json!(v),
        Value::Tuple(v) | Value::List(v) => Json::Array(v.iter().map(project).collect()),
        Value::Dict(v) => Json::Object(v.iter().map(|(k,v)| (k.as_text().map(|s|s.into_owned()).unwrap_or_else(||k.as_int().unwrap().to_string()),project(v))).collect()),
        Value::Bytes(v) => json!(String::from_utf8(v.clone()).unwrap()), Value::Unicode(v) => json!(v),
        Value::DbRow { descriptor, .. } => {
            let d=marshal::DbRowDescriptor::from_value(descriptor).unwrap();
            let mut fields:serde_json::Map<_,_>=d.columns.iter().map(|(n,_)|(n.clone(),project(&d.get(value,n).unwrap()))).collect();
            let quantity=d.get(value,"quantity").unwrap().as_int().unwrap();
            for (n,_) in &d.virtual_columns {fields.insert(n.clone(),match n.as_str(){"stacksize"=>json!(quantity.max(1)),"singleton"=>json!(if quantity<0 {1}else{0}),_=>panic!("unknown item virtual field")});}
            Json::Object(fields)
        }
        Value::Instance(_,state) => project(state),
        other => panic!("unexpected withdrawal wire value: {other:?}"),
    }
}

pub(crate) struct Pilot {
    pub client: Client, pub account: i64, pub character: i64, pub ship: i64,
    pub station: i64, pub notices: tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,
    _peer: tokio::net::TcpStream,
}
impl Pilot {
    pub async fn new(db:&Db, resources:Option<&Client>, station:Option<i64>) -> Self {
        let (mut client,peer)=if let Some(c)=resources {
            let cfg=c.cfg.clone();let sde=c.sde.clone();let world=c.world.clone();
            let login=crate::handshake::Login {user_id:0,user_name:"withdrawal".into(),role:0,client_id:0,session_id:0,language_id:"EN".into()};
            let (_,peer,client)=crate::services::tests::connected_client(db.clone(),sde,world,cfg,login).await;(client,peer)
        } else {crate::services::tests::client(db.clone(),0).await};
        let nonce=crate::handshake::rand_i64().unsigned_abs();
        let account=authentication::register(db,&format!("plex-withdrawal-{nonce}"),b"fixture",ROLE_PLAYER_LOGIN,100).await.unwrap().user_id;
        client.login.user_id=account;client.login.client_id=account;client.login.session_id=account;
        client.session.apply(vec![("userid",Value::Int(account)),("role",Value::Int(ROLE_PLAYER_LOGIN))]);
        // Client defaults are Caldari/Deteis, verified against startup data rather
        // than a synthetic race or station fixture.
        let race=client.sde.characters.race(1).unwrap().race_id;
        let bloodline=client.sde.characters.bloodline(1).unwrap().bloodline_id;
        let school=client.sde.characters.schools_for_race(i32::try_from(race).unwrap()).find(|s|s.corporation_id.is_some() && s.starting_stations.iter().any(|&id|client.sde.map.station(id).is_some())).unwrap().school_id;
        let created=infinity_social::character::creation::create(db,&client.sde,account,infinity_social::character::creation::NewPilot {
            name:format!("VaultPilot{account}"),race,bloodline,gender:1,ancestry:None,school:Some(school),station,
            balance:infinity_config::game().characters.starting_isk,appearance:marshal::dumps(&Value::None),portrait:marshal::dumps(&Value::None),
        },0.0).await.unwrap();
        let (sender,notices)=tokio::sync::mpsc::unbounded_channel();client.notify_tx=sender;
        rpc(&mut client,"charUnboundMgr","SelectCharacterID",&[Value::Int(created.char_id)],None).await.unwrap();
        rpc(&mut client,"crimewatch","SetSafetyLevel",&[Value::Int(2)],Some(created.char_id)).await.unwrap();
        let ship=client.session.int("shipid").unwrap();
        let mut pilot=Self {client,account,character:created.char_id,ship,station:created.station_id,notices,_peer:peer};
        pilot.drain();pilot
    }
    pub fn drain(&mut self) {while self.notices.try_recv().is_ok(){} self.client.outbox.clear();}
    pub async fn cleanup(mut self) {
        crate::services::charsel::log_off(&mut self.client).await.unwrap();
        self.client.db.execute("DELETE FROM game.item_attributes WHERE item_id IN (SELECT item_id FROM game.items WHERE owner_id=$1)",&[&self.character]).await.unwrap();
        self.client.db.execute("UPDATE game.characters SET ship_id=NULL WHERE character_id=$1",&[&self.character]).await.unwrap();
        self.client.db.execute("DELETE FROM game.plex_vault_transactions WHERE user_id=$1",&[&self.account]).await.unwrap();
        crate::services::tests::fixture::cleanup(&self.client.db,crate::services::tests::fixture::Fixture{account:self.account,character:self.character}).await.unwrap();
    }
}
pub(crate) async fn rpc(client:&mut Client,service:&str,method:&str,args:&[Value],bound:Option<i64>) -> CallResult {
    let bind=bound.map(Value::Int);
    crate::services::dispatch(client,&Call{request:None,service,method,args,kwargs:&Value::Dict(vec![]),bound:bound.is_some(),bind_params:bind.as_ref()}).await
}

pub(crate) async fn snapshot(pilots:&[&Pilot],trade_ids:&[i64]) -> Json {
    let db=&pilots[0].client.db;let sde=&pilots[0].client.sde;
    let mut vaults=BTreeMap::new();let mut wallets=BTreeMap::new();let mut items=vec![];let mut ledger=vec![];
    for p in pilots {
        vaults.insert(p.account.to_string(),plex::balance(db,p.account).await.unwrap().parse::<i64>().unwrap());
        wallets.insert(p.character.to_string(),infinity_economy::wallets::balance(db,p.character).await.unwrap().decimal());
        for i in infinity_service::items::load_items(db,sde,ItemQuery::Owner(p.character)).await.unwrap().into_iter().filter(|i|i.type_id==TYPE_PLEX) {
            items.push(json!({"item_id":i.item_id,"type_id":i.type_id,"owner_id":i.owner_id,"location_id":i.location_id,"flag_id":i.flag_id,"quantity":i.quantity}));
        }
        for r in db.query("SELECT reference,item_id,delta::text AS quantity,kind,trade_id,user_id FROM game.plex_vault_transactions WHERE user_id=$1 AND kind <> 'opening' ORDER BY transaction_id",&[&p.account]).await.unwrap() {
            ledger.push(json!({"reference":r.get::<_,Option<i64>>("reference"),"item_id":r.get::<_,Option<i64>>("item_id"),"quantity":r.get::<_,String>("quantity").parse::<i64>().unwrap(),"kind":r.get::<_,String>("kind"),"trade_id":r.get::<_,Option<i64>>("trade_id"),"user_id":r.get::<_,i64>("user_id")}));
        }
    }
    items.sort_by_key(|i|i["item_id"].as_i64().unwrap());
    let mut escrow=vec![];let mut acceptance=BTreeMap::new();
    for &id in trade_ids {
        if let Some(t)=trades::get(db,id).await.unwrap(){acceptance.insert(id.to_string(),json!([t.accepted_a,t.accepted_b]));}
        for i in trades::items(db,id).await.unwrap(){escrow.push(json!({"trade_id":id,"item_id":i.id,"owner_id":i.owner,"origin_location":i.origin,"origin_flag":i.flag}));}
    }
    json!({"vaults":vaults,"items":items,"escrow":escrow,"acceptance":acceptance,"wallets":wallets,"ledger":ledger})
}

pub(crate) fn item_wire(p:&Pilot,id:Json,owner:i64,location:i64,quantity:i64,flag:i32)->Json {
    let t=p.client.sde.types.get(TYPE_PLEX).unwrap();
    let mut row=project(&infinity_service::items::item_row(&infinity_storage::dao::items::loading::Item {
        item_id:0,type_id:TYPE_PLEX,owner_id:owner,location_id:location,flag_id:flag,quantity,singleton:false,
        group_id:i64::from(t.group_id.unwrap()),category_id:i64::from(t.category_id.unwrap()),custom_info:None,binding_owner:None,
    }));row["itemID"]=id;row
}
pub(crate) fn withdrawal_after(before:&Json,p:&Pilot,id:&str,amount:i64,location:i64,flag:i32,trade:Option<i64>)->Json {
    let mut after=before.clone();let balance=after["vaults"][p.account.to_string()].as_i64().unwrap()-amount;
    after["vaults"][p.account.to_string()]=json!(balance);
    after["items"].as_array_mut().unwrap().push(json!({"item_id":symbol("item",id),"type_id":TYPE_PLEX,"owner_id":p.character,"location_id":location,"flag_id":flag,"quantity":amount}));
    after["ledger"].as_array_mut().unwrap().push(json!({"reference":symbol("reference",id),"item_id":symbol("item",id),"quantity":-amount,"kind":if trade.is_some(){"direct_trade_withdrawal"}else if id=="market"{"market_withdrawal"}else{"inventory_withdrawal"},"trade_id":trade,"user_id":p.account}));
    if let Some(trade)=trade {
        after["acceptance"][trade.to_string()]=json!([false,false]);
        after["escrow"].as_array_mut().unwrap().push(json!({"trade_id":trade,"item_id":symbol("item",id),"owner_id":p.character,"origin_location":p.station,"origin_flag":FLAG_HANGAR}));
    }after
}
pub(crate) fn row(id:&str,kind:&str,service:&str,method:&str,call:&str,recipients:&[i64],value:Json)->Json {
    json!({"id":id,"kind":kind,"service":service,"method":method,"call_id":call,"recipients":recipients,"value":value,"authority":AUTHORITY})
}
pub(crate) fn plan_withdrawal(expected:&mut Vec<Json>,p:&Pilot,other:Option<&Pilot>,id:&str,args:&[Value],balance:i64) {
    expected.push(row(&format!("{id}.request"),"request","invbroker","WithdrawPlexFromVault",id,&[p.character],json!([project(&Value::Tuple(args.to_vec())),{}])));
    expected.push(row(&format!("{id}.response"),"response","invbroker","WithdrawPlexFromVault",id,&[p.character],symbol("reference",id)));
    let location=args[1].as_int().unwrap();let amount=args[0].as_int().unwrap();let flag=if other.is_some(){FLAG_HANGAR}else{i32::try_from(args[3].as_int().unwrap()).unwrap()};
    let item=item_wire(p,symbol("item",id),p.character,location,amount,flag);
    expected.push(row(&format!("{id}.OnAurumChangeFromVgs.{}",p.character),"notification","invbroker","OnAurumChangeFromVgs",id,&[p.character],json!([{"userid":p.account,"balance":balance}])));
    for recipient in std::iter::once(p.character).chain(other.map(|p|p.character)) {
        expected.push(row(&format!("{id}.OnItemChange.{recipient}"),"notification","invbroker","OnItemChange",id,&[recipient],json!([item,{IX_LOCATION_ID.to_string():0},null])));
        if other.is_some(){expected.push(row(&format!("{id}.OnTradeOffer.{recipient}"),"notification","invbroker","OnTradeOffer",id,&[recipient],json!([location,[false,false]])));}
    }
    if let Some(other)=other {expected.push(row(&format!("{id}.OnPrimingNeededForTradeItems.{}",other.character),"notification","invbroker","OnPrimingNeededForTradeItems",id,&[other.character],json!([[symbol("item",id)]])));}
    expected.push(row(&format!("{id}.OnPlexItemAddedToInventory.{}",p.character),"notification","invbroker","OnPlexItemAddedToInventory",id,&[p.character],json!([symbol("item",id),symbol("reference",id)])));
}

pub(crate) struct Capture {directory:Option<PathBuf>,name:String,run:String,receipt:Json,frozen:Vec<u8>,expected:Vec<Json>,records:Vec<Json>,pub observed:Json,pub bindings:Json,pub effective_cargo:Json}
impl Capture {
    pub fn freeze(name:&str,expected:Vec<Json>,oracle:Json)->Self {
        let directory=std::env::var_os("PLEX_WITHDRAWALS_CAPTURE_DIR").map(PathBuf::from);
        let run=std::env::var("PLEX_WITHDRAWALS_CAPTURE_RUN").unwrap_or_else(|_|format!("{}-{name}",std::process::id()));
        let receipt=if directory.is_some(){
            let source:Json=serde_json::from_str(&std::env::var("PLEX_WITHDRAWALS_CAPTURE_SOURCE").expect("Main supplies actual source/command receipt")).unwrap();
            let mut f=std::fs::File::open(std::env::current_exe().unwrap()).unwrap();let mut hash=sha2::Sha256::new();let mut buffer=[0;16384];
            loop{let n=f.read(&mut buffer).unwrap();if n==0{break}hash.update(&buffer[..n]);}
            json!({"source":source,"binary":hex(&hash.finalize()),"run":run,"boundary":"production service return followed by queued Macho notices; no gateway subscriber"})
        }else{Json::Null};
        let frozen=serde_json::to_vec(&json!({"records":expected,"oracle":oracle})).unwrap();
        if let Some(dir)=&directory{let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(format!("{name}.frozen.json"))).unwrap();f.write_all(&frozen).unwrap();f.sync_all().unwrap();}
        let capture=Self{directory,name:name.into(),run,receipt,frozen,expected,records:vec![],observed:json!({}),bindings:json!({}),effective_cargo:Json::Null};capture.save();capture
    }
    pub fn save(&self){if let Some(dir)=&self.directory{
        for (suffix,value) in [("capture",json!({"schema":"plex-vault-withdrawals-production-capture-v1","fixture":"real-gameplay","run_id":self.run,"records":self.records,"observed_after":self.observed,"bindings":self.bindings,"effective_cargo":self.effective_cargo})),("expectations",json!({"schema":"plex-vault-withdrawals-expectations-v1","run_id":self.run,"records":self.expected,"frozen_template_hex":hex(&self.frozen),"frozen_template_size":self.frozen.len(),"frozen_template_sha256":infinity_core::hash::sha256_hex(&self.frozen)}))] {
            let path=dir.join(format!("{}.{suffix}.json",self.name));let temp=path.with_extension("partial");let f=std::fs::File::create(&temp).unwrap();serde_json::to_writer_pretty(&f,&value).unwrap();f.sync_all().unwrap();std::fs::rename(temp,path).unwrap();
        }
    }}
    fn record(&mut self,id:&str,kind:&str,service:&str,method:&str,call:&str,recipient:i64,value:&Value){self.records.push(json!({"id":id,"kind":kind,"service":service,"method":method,"call_id":call,"recipients":[recipient],"marshal_hex":hex(&marshal::dumps(value)),"receipt":self.receipt}));}
    pub async fn call(&mut self,p:&mut Pilot,mut other:Option<&mut Pilot>,trade_ids:&[i64],id:&str,service:&str,method:&str,args:&[Value],bound:Option<i64>)->CallResult {
        self.record(&format!("{id}.request"),"request",service,method,id,p.character,&Value::tuple([Value::Tuple(args.to_vec()),Value::Dict(vec![])]));self.save();
        let result=rpc(&mut p.client,service,method,args,bound).await;
        let (kind,value)=match &result{Ok(v)=>("response",v.clone()),Err(CallError::User{msg,dict})=>("error",Value::tuple([Value::str(msg),Value::Dict(dict.iter().map(|(k,v)|(Value::str(k),v.clone())).collect())])),Err(e)=>("error",Value::unicode(format!("{e:?}")))};
        self.record(&format!("{id}.{kind}"),kind,service,method,id,p.character,&value);
        let mut actual=vec![(format!("{id}.{kind}"),value)];
        for pilot in std::iter::once(&mut *p).chain(other.as_deref_mut()) {
            for packet in std::mem::take(&mut pilot.client.outbox) {
                if let infinity_wire::macho::Address::Broadcast { broadcast_id, .. }=&packet.destination {
                    let event=broadcast_id.as_text().unwrap().into_owned();
                    let envelope=packet.body[0].items().unwrap();
                    let payload=marshal::loads(envelope[1].as_bytes().unwrap()).unwrap();
                    let v=payload.items().unwrap()[1].clone();let key=format!("{id}.{event}.{}",pilot.character);
                    self.record(&key,"notification",service,&event,id,pilot.character,&v);actual.push((key,v));
                }
            }
            while let Ok((event,args))=pilot.notices.try_recv(){let key=format!("{id}.{event}.{}",pilot.character);let v=Value::Tuple(args);self.record(&key,"notification",service,&event,id,pilot.character,&v);actual.push((key,v));}
        }
        self.save();
        let pilots:Vec<_>=std::iter::once(&*p).chain(other.as_deref()).collect();let after=snapshot(&pilots,trade_ids).await;
        self.observed[id]=after.clone();self.save();
        if method=="WithdrawPlexFromVault" && result.is_ok(){
            let previous:Vec<i64>=self.bindings.as_object().unwrap().values().filter_map(|v|v["reference"].as_i64()).collect();
            let fresh:Vec<_>=after["ledger"].as_array().unwrap().iter().filter(|l|l["user_id"]==p.account
                && l["reference"].as_i64().is_some_and(|r|!previous.contains(&r))
                && after["items"].as_array().unwrap().iter().any(|item|item["item_id"]==l["item_id"])).collect();
            if fresh.len()==1{let l=fresh[0];self.bindings[id]=json!({"item_id":l["item_id"],"reference":l["reference"]});}self.save();
        }
        for (key,value) in actual {let expected=self.expected.iter().find(|r|r["id"]==key).unwrap_or_else(||panic!("unexpected actual notice/response {key}"));assert_eq!(project(&value),self.resolve(&expected["value"]),"wire {key}");}
        result
    }
    pub fn resolve(&self,value:&Json)->Json {
        if let Some(kind)=value.get("$").and_then(Json::as_str){return self.bindings[value["call_id"].as_str().unwrap()][if kind=="item"{"item_id"}else{"reference"}].clone();}
        match value{Json::Array(v)=>Json::Array(v.iter().map(|v|self.resolve(v)).collect()),Json::Object(v)=>Json::Object(v.iter().map(|(k,v)|(k.clone(),self.resolve(v))).collect()),v=>v.clone()}
    }
    pub fn finish(&self){self.save();let frozen:Json=serde_json::from_slice(&self.frozen).unwrap();assert_eq!(self.observed,self.resolve(&frozen["oracle"]["expected_after"]));assert_eq!(self.records.len(),self.expected.len(),"complete recipient/record set");}
}
