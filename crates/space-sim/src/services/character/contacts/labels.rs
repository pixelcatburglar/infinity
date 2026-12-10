//! Real selected-character label lifecycle and independent pre-action wire oracles.
//! Mirrors addressbookService.py label calls; shared fixtures own accounts/characters.
//! Captures use root dispatch, not a simulated graphical client or TCP delivery.
use crate::services::tests::{self, fixture, journal::{self, Capture, CONTACTS_ACCESS}};
use infinity_core::messages;
use infinity_service::{call::{CallError, notify_error, user_error}, values::{keyval, rowset}};
use infinity_storage::dao::{characters::contacts, orgs};
use marshal::Value;
use serde_json::{json, Value as Json};

const EXACT: &str = "services::character::contacts_tests::labels::personal_contact_label_lifecycle";
struct Step { id: String, actor: u8, method: &'static str, args: Vec<Value>, input: Json, result: Result<Value, CallError>, oracle: Json }
fn ok(id: &str, actor: u8, method: &'static str, args: Vec<Value>, input: Json, value: Value, oracle: Json) -> Step {
    Step { id:id.into(), actor, method, args, input, result:Ok(value), oracle }
}
fn none(id: &str, actor: u8, method: &'static str, args: Vec<Value>, input: Json) -> Step {
    ok(id,actor,method,args,input,Value::None,json!({"type":"none"}))
}
fn refusal(id: &str, actor: u8, method: &'static str, args: Vec<Value>, input: Json, error: CallError) -> Step {
    let CallError::User { msg, dict } = &error else { panic!("expected user refusal") };
    let params: Vec<_> = dict.iter().map(|(key,value)| json!([journal::scalar("str",json!(key)),journal::scalar("unicode",json!(value.as_text().unwrap()))])).collect();
    let oracle=json!({"type":"error","message":msg,"params":{"type":"dict","items":params}});
    Step { id:id.into(), actor, method, args, input, result:Err(error), oracle }
}
fn labels(rows: &[(i64, &str, Option<i32>)]) -> (Value, Json) {
    let values = rows.iter().map(|(id,name,color)| (Value::Int(*id),keyval([
        ("labelID",Value::Int(*id)),("name",Value::unicode(*name)),("color",color.map(|c| Value::Int(i64::from(c))).unwrap_or(Value::None)),
    ]))).collect();
    let nodes:Vec<_>=rows.iter().map(|(id,name,color)| json!([journal::scalar("int",json!(id)),{"type":"keyval","fields":[
        ["labelID",journal::scalar("int",json!(id))],["name",journal::scalar("unicode",json!(name))],
        ["color",color.map(|color|journal::scalar("int",json!(color))).unwrap_or(json!({"type":"none"}))]
    ]}])).collect();
    (Value::Dict(values),json!({"type":"dict","items":nodes}))
}
fn contact_list(target: i64, mask: i64) -> (Value, Json) {
    (keyval([
        ("addresses",rowset(&["contactID","inWatchlist","relationshipID","labelMask"],vec![vec![Value::Int(target),Value::Bool(false),Value::Float(5.0),Value::Int(mask)]])),
        ("blocked",rowset(&["senderID"],vec![])),
    ]),json!({"type":"contact-list","rows":[{"contactID":target,"inWatchlist":false,"relationshipID":5.0,"labelMask":mask}],"blocked":[]}))
}
fn read_labels(steps: &mut Vec<Step>, id: &str, actor: u8, rows: &[(i64,&str,Option<i32>)]) {
    let (value,oracle)=labels(rows); steps.push(ok(id,actor,"GetLabels",vec![],json!([]),value,oracle));
}
fn read_contacts(steps: &mut Vec<Step>, id: &str, target: i64, mask: i64) {
    let (value,oracle)=contact_list(target,mask); steps.push(ok(id,0,"GetContactList",vec![],json!([]),value,oracle));
}
fn sort_mapping(value: &mut Value) {
    if let Value::Dict(pairs)=value { pairs.sort_by_key(|(key,_)|key.as_int().unwrap()); }
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn personal_contact_label_lifecycle() {
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner=fixture::create(&db).await.unwrap();
    let other=fixture::create(&db).await.unwrap();
    let target=fixture::create(&db).await.unwrap();
    let scenario=crate::tests::catch_scenario(async {
        let mut steps=vec![];
        for (id,actor,contact) in [("add-contact",0,target.character),("other-contact",1,owner.character)] {
            steps.push(none(id,actor,"AddContact",vec![Value::Int(contact),Value::Float(5.0),Value::Bool(false),Value::Bool(false),Value::None],json!([contact,5.0,false,false,null])));
        }
        for (id,name,bit,color) in [("create-first","Friends",1,None),("create-second","Fleet",2,Some(0))] {
            steps.push(ok(id,0,"CreateLabel",vec![Value::unicode(name),color.map(|c|Value::Int(i64::from(c))).unwrap_or(Value::None)],json!([name,color]),Value::Int(bit),journal::scalar("int",json!(bit))));
        }
        steps.push(refusal("duplicate",0,"CreateLabel",vec![Value::unicode(" friends ")],json!([" friends "]),notify_error(messages::contacts::LABEL_NAME_EXISTS)));
        steps.push(refusal("blank",0,"CreateLabel",vec![Value::unicode(" \t")],json!([" \t"]),user_error(messages::MSG_MAIL_LABEL_MUST_PROVIDE_NAME,vec![])));
        let long="x".repeat(41);
        steps.push(refusal("long-name",0,"CreateLabel",vec![Value::unicode(long.clone())],json!([long]),notify_error(messages::contacts::LABEL_NAME_TOO_LONG)));
        steps.push(refusal("bad-color",0,"CreateLabel",vec![Value::unicode("Bad"),Value::Int(18)],json!(["Bad",18]),notify_error(messages::contacts::INVALID_LABEL)));
        steps.push(refusal("rename-duplicate",0,"EditLabel",vec![Value::Int(1),Value::unicode("Fleet"),Value::None],json!([1,"Fleet",null]),notify_error(messages::contacts::LABEL_NAME_EXISTS)));
        steps.push(none("rename",0,"EditLabel",vec![Value::Int(1),Value::unicode(" Allies "),Value::None],json!([1," Allies ",null])));
        steps.push(none("recolor",0,"EditLabel",vec![Value::Int(1),Value::None,Value::Int(17)],json!([1,null,17])));
        steps.push(none("assign",0,"AssignLabels",vec![Value::list([Value::Int(target.character)]),Value::Int(3)],json!([[target.character],3])));
        read_contacts(&mut steps,"assigned",target.character,3);
        steps.push(none("remove",0,"RemoveLabels",vec![Value::list([Value::Int(target.character)]),Value::Int(1)],json!([[target.character],1])));
        read_contacts(&mut steps,"removed",target.character,2);
        steps.push(refusal("invalid-mask",0,"AssignLabels",vec![Value::list([Value::Int(target.character)]),Value::Int(8)],json!([[target.character],8]),notify_error(messages::contacts::INVALID_LABEL)));
        steps.push(refusal("negative-mask",0,"RemoveLabels",vec![Value::list([Value::Int(target.character)]),Value::Int(-1)],json!([[target.character],-1]),notify_error(messages::contacts::INVALID_LABEL)));
        steps.push(refusal("foreign-label",1,"DeleteLabel",vec![Value::Int(2)],json!([2]),notify_error(messages::contacts::INVALID_LABEL)));
        steps.push(none("foreign-contact",0,"AssignLabels",vec![Value::list([Value::Int(owner.character)]),Value::Int(1)],json!([[owner.character],1])));
        for (id,method,args,input) in [
            ("foreign-read","GetLabels",vec![],json!([])),
            ("foreign-contacts-read","GetContactList",vec![],json!([])),
            ("foreign-write","CreateLabel",vec![Value::unicode("Forbidden")],json!(["Forbidden"])),
        ] { steps.push(refusal(id,2,method,args,input,notify_error(messages::contacts::INVALID_LABEL))); }
        read_labels(&mut steps,"cold-labels",0,&[(1,"Allies",Some(17)),(2,"Fleet",Some(0))]);
        read_contacts(&mut steps,"cold-contacts",target.character,2);
        // All bits are allocated through real RPCs, not inserted definitions.
        for bit in 2..63 {
            let id=if bit==62 {"high-bit".into()} else {format!("fill-{bit}")};
            let name=format!("Label {bit}");
            steps.push(ok(&id,0,"CreateLabel",vec![Value::unicode(name.clone())],json!([name]),Value::Int(1_i64<<bit),journal::scalar("int",json!(1_i64<<bit))));
        }
        steps.push(refusal("full-limit",0,"CreateLabel",vec![Value::unicode("Overflow")],json!(["Overflow"]),notify_error(messages::LABEL_LIMIT_REACHED)));
        let high=1_i64<<62;
        steps.push(none("assign-high",0,"AssignLabels",vec![Value::list([Value::Int(target.character)]),Value::Int(high|1)],json!([[target.character],high|1])));
        read_contacts(&mut steps,"high-contacts",target.character,high|3);
        steps.push(none("delete-high",0,"DeleteLabel",vec![Value::Int(high)],json!([high])));
        steps.push(none("delete",0,"DeleteLabel",vec![Value::Int(1)],json!([1])));
        read_contacts(&mut steps,"deleted-contacts",target.character,2);
        let names:Vec<_>=(2..62).map(|bit|(1_i64<<bit,format!("Label {bit}"),None)).collect();
        let mut rows=vec![(2,"Fleet",Some(0))];
        rows.extend(names.iter().map(|(id,name,color)|(*id,name.as_str(),*color)));
        read_labels(&mut steps,"deleted-labels",0,&rows);
        steps.push(ok("reuse-bit",0,"CreateLabel",vec![Value::unicode("Reused")],json!(["Reused"]),Value::Int(1),journal::scalar("int",json!(1))));
        read_contacts(&mut steps,"reused-contacts",target.character,2);
        let mut plan=vec![];
        for step in &steps {
            let stream=if step.actor==0 {owner.character} else {other.character};
            journal::plan_call(&mut plan,&step.id,stream,"charMgr",step.method,step.input.clone(),step.oracle.clone());
        }
        let mut capture=Capture::freeze(CONTACTS_ACCESS,"contacts",EXACT,plan);
        let (mut client,mut peer)=tests::client(db.clone(),owner.character).await;
        for mut step in steps {
            // A fresh connection reloads labels and masks from durable storage.
            if step.id=="cold-labels" {
                let fresh=tests::client(db.clone(),owner.character).await;
                client=fresh.0; peer=fresh.1;
            }
            client.login.user_id=if step.actor==1 {other.account} else {owner.account};
            client.session.apply(vec![("charid",Value::Int(if step.actor==0 {owner.character} else {other.character}))]);
            let actual=capture.call(&mut client,&step.id,"charMgr",step.method,&step.args,None).await;
            match (&mut step.result,actual) {
                (Ok(expected),Ok(mut actual))=>{sort_mapping(expected);sort_mapping(&mut actual);assert_eq!(actual,*expected,"{}",step.id);}
                (Err(CallError::User {msg,dict}),Err(CallError::User {msg:actual,dict:params}))=>{assert_eq!(actual,*msg,"{}",step.id);assert_eq!(params,*dict,"{}",step.id);}
                (expected,actual)=>panic!("{}: expected {expected:?}, got {actual:?}",step.id),
            }
        }
        drop(peer);
        assert_eq!(contacts::list(&db,other.character).await.unwrap()[0].label_mask,0,"another owner's contacts stay unchanged");
        assert!(orgs::labels(&db,other.character).await.unwrap().is_empty());
        capture.finish();
    }).await;
    for f in [owner,other] {
        let ids:Vec<_>=contacts::list(&db,f.character).await.unwrap().iter().map(|row|row.contact_id).collect();
        contacts::delete(&db,f.character,&ids).await.unwrap();
        for label in orgs::labels(&db,f.character).await.unwrap() { orgs::delete_label(&db,label.id,f.character).await.unwrap(); }
    }
    for f in [target,other,owner] { fixture::cleanup(&db,f).await.unwrap(); }
    if let Err(panic)=scenario {std::panic::resume_unwind(panic);}
}
