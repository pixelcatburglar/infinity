//! One native-approved source-identity/time resolver over retained journal inputs.
//! Only Contributed.timestamp may resolve from the committed authoritative source;
//! quantities, prices, ownership, project IDs and audiences remain preaction inputs.
use std::collections::BTreeSet;
use serde_json::{json,Value};
use crate::{db::Db,progress::EventEnvelope};
use super::capture::{Capture,hex};

fn frame(bytes:&[u8],prefix:&str,target:&mut serde_json::Map<String,Value>){
    target.insert(format!("{prefix}_hex"),json!(hex(bytes)));
    target.insert(format!("{prefix}_size"),json!(bytes.len()));
    target.insert(format!("{prefix}_sha256"),json!(infinity_core::hash::sha256_hex(bytes)));
}
fn run_id()->String{
    std::env::var("CORPORATION_PROJECTS_CAPTURE_RECEIPT").map(|text|serde_json::from_str::<Value>(&text).unwrap()["run"].as_str().unwrap().to_owned())
        .unwrap_or_else(|_|format!("process-{}",std::process::id()))
}
fn identity(row:&Value)->Value{json!({"event_id":row["event_id"],"source_namespace":row["source_namespace"],"source_key":row["source_key"],"ordinal":row["ordinal"]})}
fn envelope(row:&EventEnvelope)->Value{
    json!({"event_id":row.event_id,"schema_version":row.schema_version,"kind":row.kind,"payload":row.payload,
        "occurred_at":row.occurred_at,"recorded_at":row.recorded_at,"source_namespace":row.source_namespace,
        "source_key":row.source_key,"ordinal":row.ordinal,"context":row.context,"causation":row.causation,
        "origin":row.origin,"subject_character_id":row.subject_character_id})
}
fn matches(row:&Value,expected:&Value,physical:&[Value])->bool{
    for(key,value)in expected.as_object().unwrap(){
        if value.get("$source_identity").is_some(){continue;}
        if row[key]!=*value{return false;}
    }
    let mut parsed=row.clone();
    for field in ["payload","context"]{parsed[field]=serde_json::from_str(row[field].as_str().unwrap()).unwrap();}
    physical.iter().all(|item|{
        let mut node=&parsed;
        for part in item["path"].as_array().unwrap(){
            node=if let Some(index)=part.as_u64(){&node[usize::try_from(index).unwrap()]}else{&node[part.as_str().unwrap()]};
        }
        *node==item["value"]
    })
}
async fn bounded(db:&Db,expected:&Value,physical:&[Value],bound:usize)->Vec<Value>{
    let kind=expected["kind"].as_str().unwrap();let actor=expected["subject_character_id"].as_i64().unwrap();
    let schema=i32::try_from(expected["schema_version"].as_i64().unwrap()).unwrap();let origin=expected["origin"].as_str().unwrap();
    let rows=db.query("SELECT event_id::text AS event_id,source_namespace,source_key,ordinal,payload::text AS payload,context::text AS context,schema_version,kind,origin,subject_character_id FROM game.progress_events WHERE subject_character_id=$1 AND kind=$2 AND schema_version=$3 AND origin=$4 ORDER BY event_id LIMIT $5",
        &[&actor,&kind,&schema,&origin,&i64::try_from(bound+1).unwrap()]).await.unwrap();
    assert!(rows.len()<=bound,"predeclared journal snapshot bound exceeded; never expand it after an outcome");
    rows.into_iter().map(|row|json!({"event_id":row.get::<_,String>("event_id"),"source_namespace":row.get::<_,String>("source_namespace"),"source_key":row.get::<_,String>("source_key"),"ordinal":row.get::<_,i64>("ordinal"),"payload":row.get::<_,String>("payload"),"context":row.get::<_,String>("context"),"schema_version":row.get::<_,i32>("schema_version"),"kind":row.get::<_,String>("kind"),"origin":row.get::<_,String>("origin"),"subject_character_id":row.get::<_,Option<i64>>("subject_character_id")}))
        .filter(|row|matches(row,expected,physical)).collect()
}
pub(super) struct SourceInput{
    symbol:String,run:String,identity:Value,physical:Vec<Value>,excluded:Vec<Value>,bound:usize,template:Value,
    producer_begin:Option<i64>,producer_commit:Option<i64>,source_read:Option<i64>,timestamp_frozen:Option<i64>,consumer_begin:Option<i64>,
    observed:Option<Value>,occurred_at:Option<i64>,time_projection:Option<Value>,
}
impl SourceInput{
    pub(super) async fn snapshot(db:&Db,symbol:&str,identity:Value,physical:Vec<Value>,allocation_authority:Value,bound:usize)->Self{
        assert!((1..=10_000).contains(&bound));assert!(!physical.is_empty());assert_eq!(identity.as_object().unwrap().len(),7);
        let allocated:BTreeSet<_>=identity.as_object().unwrap().iter().filter(|(_,value)|value.get("$source_identity").is_some()).map(|(key,_)|key.as_str()).collect();
        let explained:BTreeSet<_>=allocation_authority.as_object().unwrap().keys().map(String::as_str).collect();assert_eq!(allocated,explained);
        let excluded:Vec<_>=bounded(db,&identity,&physical,bound).await.iter().map(identity_of).collect();
        let run=run_id();let snapshot=serde_json::to_vec(&json!({"run":run,"identity":identity,"physical":physical,"identities":excluded,"before_producer":true,"authority":"complete bounded preaction journal snapshot for the exact fixture source selector"})).unwrap();
        let mut selector=serde_json::Map::from_iter([("bound".into(),json!(bound)),("match_count".into(),json!(1)),("physical".into(),json!(physical)),("excluded_identities".into(),json!(excluded))]);frame(&snapshot,"snapshot",&mut selector);
        let template=json!({"authority_kind":"journal","symbol":symbol,"run":run,"identity":identity,"allocation_authority":allocation_authority,"selector":selector});
        Self{symbol:symbol.into(),run,identity,physical,excluded,bound,template,producer_begin:None,producer_commit:None,source_read:None,timestamp_frozen:None,consumer_begin:None,observed:None,occurred_at:None,time_projection:None}
    }
    pub(super) fn with_time_projection(mut self,projection:Value)->Self{
        assert!(self.producer_begin.is_none());self.template["time_projection"]=projection.clone();
        self.time_projection=Some(projection);self
    }
    pub(super) fn template(&self)->Value{self.template.clone()}
    pub(super) fn begin(&mut self,capture:&mut Capture){assert!(self.producer_begin.is_none());self.producer_begin=Some(capture.sequence());}
    pub(super) fn committed(&mut self,capture:&mut Capture){assert!(self.producer_begin.is_some()&&self.producer_commit.is_none());self.producer_commit=Some(capture.sequence());}
    pub(super) async fn observe(&mut self,db:&Db,capture:&mut Capture){
        assert!(self.producer_commit.is_some()&&self.observed.is_none()&&self.consumer_begin.is_none());
        let candidates:Vec<_>=bounded(db,&self.identity,&self.physical,self.bound).await.into_iter().filter(|row|!self.excluded.contains(&identity(row))).collect();
        assert_eq!(candidates.len(),1,"source selector must identify exactly one new real committed envelope");
        let row=&candidates[0];let source=crate::dao::progress::source(db,row["source_namespace"].as_str().unwrap(),row["source_key"].as_str().unwrap()).await.unwrap().unwrap();
        let observed=envelope(&source);assert!(matches(&observed,&self.identity,&self.physical));
        let consumer=crate::services::projects::progress::registration().consumer_key;
        let pending=db.query_one("SELECT state FROM game.progress_deliveries WHERE consumer_key=$1 AND event_id=$2::text::uuid",&[&consumer,&source.event_id]).await.unwrap().get::<_,String>("state");
        assert_eq!(pending,"pending","the real project consumer cannot have consumed the source before timestamp freeze");
        self.source_read=Some(capture.sequence());
        self.occurred_at=Some(source_time(&source,self.time_projection.as_ref()));self.observed=Some(observed);
        self.timestamp_frozen=Some(capture.sequence());
    }
    pub(super) fn occurred_at(&self)->i64{self.occurred_at.expect("independent source timestamp must be frozen before use")}
    pub(super) fn consumer_begin(&mut self,capture:&mut Capture){assert!(self.timestamp_frozen.is_some()&&self.consumer_begin.is_none());self.consumer_begin=Some(capture.sequence());}
    pub(super) fn consumer_dispatched(self,capture:&mut Capture){
        let notification_dispatch=capture.sequence();let observed=self.observed.unwrap();
        let evidence=serde_json::to_vec(&json!({"selector":{"identity":self.identity,"physical":self.physical,"excluded_identities":self.excluded,"bound":self.bound,"match_count":1},"rows":[observed]})).unwrap();
        let order=serde_json::to_vec(&json!({"run":self.run,"source_namespace":observed["source_namespace"],"source_key":observed["source_key"],"template_frozen":1,
            "producer_begin":self.producer_begin.unwrap(),"producer_commit":self.producer_commit.unwrap(),"source_read":self.source_read.unwrap(),"timestamp_frozen":self.timestamp_frozen.unwrap(),"consumer_begin":self.consumer_begin.unwrap(),"notification_dispatch":notification_dispatch,"consumer_started_before_freeze":false,
            "authority":"one real fixture producer, independent journal read, then explicitly scheduled sole project apply/dispatch"})).unwrap();
        let mut entry=serde_json::Map::from_iter([("authority".into(),json!("independently retained authoritative source before project receipt consumption")),("bound".into(),json!(self.bound)),("match_count".into(),json!(1))]);
        frame(&evidence,"evidence",&mut entry);frame(&order,"order",&mut entry);capture.source_timestamp(&self.symbol,Value::Object(entry));
    }
}
fn identity_of(row:&Value)->Value{identity(row)}
fn source_time(source:&EventEnvelope,projection:Option<&Value>)->i64{
    let composite=matches!(source.kind.as_str(),"CombatActionsApplied"|"OreMined");
    let Some(projection)=projection else{assert!(!composite,"composite sources cannot fall back to envelope time");return source.occurred_at;};
    let(name,field,identity)=match source.kind.as_str(){
        "CombatActionsApplied"=>("combat-accepted-actions-max","actions","settlement"),
        "OreMined"=>("mining-accepted-slices-max","slices","log_id"),
        _=>panic!("time projection is only defined for the two canonical composite sources"),
    };
    assert_eq!(projection["name"],name);
    let payload:Value=serde_json::from_str(&source.payload).unwrap();
    let members=payload[&source.kind][field].as_array().unwrap();
    let mut raw=std::collections::BTreeMap::new();
    for member in members{
        let key=serde_json::to_string(&member[identity]).unwrap();
        assert!(raw.insert(key,member["occurred_at"].as_i64().unwrap()).is_none(),"duplicate authoritative composite member");
    }
    assert_eq!(projection["selection"],"all-members");
    assert!(projection["excluded"].as_array().unwrap().is_empty(),"all-members cannot conceal a nonmatching source member");
    assert_eq!(raw.len(),usize::try_from(projection["exact_count"].as_u64().unwrap()).unwrap());
    raw.values().copied().max().expect("the entire predeclared composite source must be nonempty")
}

/// The sole non-journal authority: committed custody mining rows which the
/// production terminal transaction itself bridges into the canonical journal.
pub(super) struct MiningLedgerInput{
    symbol:String,run:String,physical:Value,excluded:Vec<i64>,bound:usize,template:Value,
    begin:Option<i64>,commit:Option<i64>,read:Option<i64>,frozen:Option<i64>,consumer:Option<i64>,row:Option<Value>,
}
async fn ledger_rows(db:&Db,physical:&Value,bound:usize)->Vec<Value>{
    let actor=physical["character_id"].as_i64().unwrap();let ship=physical["source_ship_id"].as_i64().unwrap();
    let rows=db.query("SELECT row_to_json(l)::text AS raw FROM game.character_mining_ledger l WHERE character_id=$1 AND source_ship_id=$2 ORDER BY log_id LIMIT $3",
        &[&actor,&ship,&i64::try_from(bound+1).unwrap()]).await.unwrap();
    assert!(rows.len()<=bound,"the preaction mining selector bound must not expand");
    rows.into_iter().map(|row|serde_json::from_str::<Value>(&row.get::<_,String>("raw")).unwrap())
        .filter(|row|physical.as_object().unwrap().iter().all(|(key,value)|row.get(key)==Some(value))).collect()
}
impl MiningLedgerInput{
    pub(super) async fn snapshot(db:&Db,symbol:&str,physical:Value,bound:usize)->Self{
        assert!((1..=10_000).contains(&bound));assert_eq!(physical.as_object().unwrap().len(),7);
        let excluded:Vec<_>=ledger_rows(db,&physical,bound).await.iter().map(|row|row["log_id"].as_i64().unwrap()).collect();
        let run=run_id();let raw=serde_json::to_vec(&json!({"run":run,"physical":physical,"log_ids":excluded,"before_producer":true,"authority":"complete bounded preaction snapshot of the physical custody mining source"})).unwrap();
        let mut selector=serde_json::Map::from_iter([("bound".into(),json!(bound)),("match_count".into(),json!(1)),("physical".into(),physical.clone()),("excluded_log_ids".into(),json!(excluded))]);frame(&raw,"snapshot",&mut selector);
        let template=json!({"authority_kind":"mining-ledger","symbol":symbol,"run":run,"identity":{"source_namespace":"business","source_key_prefix":"OreMined:","schema_version":3,"kind":"OreMined","origin":"natural","subject_character_id":physical["character_id"],"ordinal":0},"selector":selector});
        Self{symbol:symbol.into(),run,physical,excluded,bound,template,begin:None,commit:None,read:None,frozen:None,consumer:None,row:None}
    }
    pub(super) fn template(&self)->Value{self.template.clone()}
    pub(super) fn begin(&mut self,capture:&mut Capture){assert!(self.begin.is_none());self.begin=Some(capture.sequence());}
    pub(super) fn committed(&mut self,capture:&mut Capture){assert!(self.begin.is_some()&&self.commit.is_none());self.commit=Some(capture.sequence());}
    pub(super) async fn observe(&mut self,db:&Db,capture:&mut Capture){
        assert!(self.commit.is_some()&&self.row.is_none()&&self.consumer.is_none());
        let mut rows:Vec<_>=ledger_rows(db,&self.physical,self.bound).await.into_iter().filter(|row|!self.excluded.contains(&row["log_id"].as_i64().unwrap())).collect();
        assert_eq!(rows.len(),1);let row=rows.remove(0);assert_eq!(row["progress_aggregated"],false);
        let key=format!("OreMined:{}",row["log_id"].as_i64().unwrap());
        assert!(crate::dao::progress::source(db,"business",&key).await.unwrap().is_none(),"the ledger must remain genuinely unjournalled before the terminal bridge");
        self.read=Some(capture.sequence());self.row=Some(row);self.frozen=Some(capture.sequence());
    }
    pub(super) fn occurred_at(&self)->i64{self.row.as_ref().unwrap()["event_time"].as_i64().unwrap()}
    pub(super) fn consumer_begin(&mut self,capture:&mut Capture){assert!(self.frozen.is_some()&&self.consumer.is_none());self.consumer=Some(capture.sequence());}
    pub(super) async fn consumer_dispatched(self,db:&Db,capture:&mut Capture){
        let dispatch=capture.sequence();let row=self.row.unwrap();let log=row["log_id"].as_i64().unwrap();let key=format!("OreMined:{log}");
        let evidence=serde_json::to_vec(&json!({"authority_kind":"mining-ledger","selector":{"physical":self.physical,"excluded_log_ids":self.excluded,"bound":self.bound,"match_count":1},"rows":[row],"journal_absence":{"selector":{"source_namespace":"business","source_key":key},"rows":[]}})).unwrap();
        let mut rows=ledger_rows(db,&self.physical,self.bound).await.into_iter().filter(|value|value["log_id"]==row["log_id"]).collect::<Vec<_>>();
        assert_eq!(rows.len(),1);let ledger=rows.remove(0);let mut unchanged=ledger.clone();unchanged["progress_aggregated"]=json!(false);assert_eq!(unchanged,row);assert_eq!(ledger["progress_aggregated"],true);
        let source=crate::dao::progress::source(db,"business",&key).await.unwrap().unwrap();assert_eq!(source.ordinal,0);
        let receipts=db.query("SELECT consumer_key,event_id::text AS event_id,state FROM game.progress_deliveries WHERE consumer_key='corporation-projects' AND event_id=$1::text::uuid",&[&source.event_id]).await.unwrap();
        assert_eq!(receipts.len(),1);assert_eq!(receipts[0].get::<_,String>("state"),"applied");
        let receipt=json!({"consumer_key":receipts[0].get::<_,String>("consumer_key"),"event_id":receipts[0].get::<_,String>("event_id"),"state":receipts[0].get::<_,String>("state")});
        let bridge=serde_json::to_vec(&json!({"run":self.run,"log_id":log,"ledger":ledger,"journal_rows":[envelope(&source)],"receipt_rows":[receipt]})).unwrap();
        let bridge_read=capture.sequence();
        let order=serde_json::to_vec(&json!({"run":self.run,"source_namespace":"business","source_key":key,"template_frozen":1,"producer_begin":self.begin.unwrap(),"producer_commit":self.commit.unwrap(),"source_read":self.read.unwrap(),"timestamp_frozen":self.frozen.unwrap(),"consumer_begin":self.consumer.unwrap(),"notification_dispatch":dispatch,"bridge_read":bridge_read,"consumer_started_before_freeze":false,"authority":"real custody delivery committed between terminal preparation and guarded admission; source read before resume; sole terminal bridge and receipt applied once"})).unwrap();
        let mut entry=serde_json::Map::from_iter([("authority".into(),json!("canonical committed mining ledger before its sole production terminal bridge")),("bound".into(),json!(self.bound)),("match_count".into(),json!(1))]);
        frame(&evidence,"evidence",&mut entry);frame(&order,"order",&mut entry);frame(&bridge,"bridge",&mut entry);capture.source_timestamp(&self.symbol,Value::Object(entry));
    }
}
