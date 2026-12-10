//! Real mission reward, timed bonus and full-tax wallet consumer scenario.
use super::*;
use crate::services::tests::journal as capture;
use infinity_core::consts::{ACCOUNT_CASH, FILETIME_HOUR, TYPE_CREDITS};
use infinity_service::{call::Call, values::value_field};
use serde_json::{json, Value as Json};

const EXACT: &str = "services::missions::mechanics::tests::journal::mission_rewards_bonus_and_full_tax_are_journaled_once";
/// Client appConst mission reward/bonus and their corporation tax reference types.
const REWARD: i32 = 33;
const BONUS: i32 = 34;
const REWARD_TAX: i32 = 93;
const BONUS_TAX: i32 = 94;

fn financial_state(net: i128, tax: i128, balance: i128, personal_rows: i64, corporate_rows: i64) -> Json {
    json!({"gross_cents":(net+tax).to_string(),"net_cents":net.to_string(),"tax_cents":tax.to_string(),
        "personal_balance_cents":balance.to_string(),"personal_journal_rows":personal_rows.to_string(),"corporate_journal_rows":corporate_rows.to_string()})
}

fn row(actor: i64, issuer: i64, mission: i32, entry: i32, now: i64, amount: f64, balance: f64, description: Json) -> Json {
    json!({"type":"keyval","fields":[
        ["transactionID",{"type":"int","min":1,"max":i64::MAX}],
        ["transactionDate",{"type":"int","min":now,"max":now+FILETIME_HOUR}],
        ["entryTypeID",capture::scalar("int",json!(entry))],
        ["ownerID1",capture::scalar("int",json!(issuer))],
        ["ownerID2",capture::scalar("int",json!(actor))],
        ["referenceID",capture::scalar("int",json!(mission))],
        ["amount",capture::scalar("float",json!(amount))],
        ["balance",capture::scalar("float",json!(balance))],
        ["description",description]
    ]})
}
fn derived(mut parent: Json, index: usize, corp: i64, tax_entry: i32, tax: f64, percentage: f64) -> Json {
    let mut child = parent.clone();
    let fields = child["fields"].as_array_mut().unwrap();
    fields[2][1] = capture::scalar("int",json!(tax_entry));
    fields[4][1] = capture::scalar("int",json!(corp));
    fields[6][1] = capture::scalar("float",json!(-tax));
    fields[8][1] = json!({"type":"wallet-tax-description","label":if tax_entry==REWARD_TAX {"UI/Wallet/WalletWindow/HintAgentRewardTax"} else {"UI/Wallet/WalletWindow/HintAgentBonusRewardTax"},"corporation_id":corp,"tax_percentage":percentage,"minimum_tax_amount":100000.0,"currency":0});
    fields.push(json!(["sortValue",{"type":"float","min":1.5,"max":i64::MAX as f64}]));
    for index in [6,7] {
        let value = parent["fields"][index][1]["value"].as_f64().unwrap();
        parent["fields"][index][1] = capture::scalar("float",json!(value+tax));
    }
    json!({"index":index,"parent":parent,"children":{"type":"list","items":[child]}})
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn mission_rewards_bonus_and_full_tax_are_journaled_once() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let first = fixture::create(&db).await.unwrap();
    let second = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db, first.character, 60000001).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let db = test_db;
        let (c, _peer) = client(db.clone(), first.character).await;
        let step = c.sde.missions.steps().find(|step| {
            let Some(agent) = super::super::super::agent(step.agent) else { return false };
            agent.corp_id != infinity_core::consts::CORP_HERALDRY && c.sde.map.station(agent.station_id).is_some()
                && c.sde.missions.get(step.mission_id).is_some_and(|m| m.reward_type==Some(TYPE_CREDITS as i32)
                    && m.reward_quantity.is_some_and(|q|q>100_000) && m.bonus_isk>100_000 && m.bonus_minutes>0
                    && m.template.as_deref().is_some_and(|t|t.ends_with("KillMission")))
        }).expect("authored epic kill mission with primary and timed ISK rewards");
        let mission_id = step.mission_id;
        let agent = *super::super::super::agent(step.agent).unwrap();
        let data = c.sde.missions.get(mission_id).unwrap();
        let gross = data.reward_quantity.unwrap() as f64;
        let bonus = data.bonus_isk as f64;
        let now = infinity_core::time::filetime_now();
        let args = [Value::Int(i64::from(ACCOUNT_CASH)),Value::None,Value::None,Value::Bool(false)];
        let mut plan = vec![];
        for (id,pilot,rate) in [("quarter",first.character,0.25),("full",second.character,1.0)] {
            let primary_tax = gross*rate;
            let bonus_tax = bonus*rate;
            let primary_net = gross-primary_tax;
            let bonus_net = bonus-bonus_tax;
            let primary = row(pilot,agent.id,mission_id,REWARD,now,primary_net,primary_net,capture::scalar("text",json!(format!("{{93: [{corp}, {:.2}]}}",primary_tax))));
            let timed = row(pilot,agent.id,mission_id,BONUS,now,bonus_net,primary_net+bonus_net,capture::scalar("text",json!(format!("{{94: [{corp}, {:.2}]}}",bonus_tax))));
            capture::plan_call(&mut plan,id,pilot,"account","GetTransactions",json!([ACCOUNT_CASH,null,null,false]),json!({"type":"list","items":[timed.clone(),primary.clone()]}));
            plan.last_mut().unwrap()["derived"] = json!([
                derived(timed,0,corp,BONUS_TAX,bonus_tax,rate*100.0),
                derived(primary,1,corp,REWARD_TAX,primary_tax,rate*100.0)
            ]);
            let net_cents = ((primary_net+bonus_net)*100.0) as i128;
            let tax_cents = ((primary_tax+bonus_tax)*100.0) as i128;
            plan.push(json!({"id":id,"kind":"state","stream":pilot.to_string(),"observed":financial_state(net_cents,tax_cents,net_cents,2,2)}));
        }
        let mut evidence = capture::Capture::freeze(capture::WALLET,"wallet-tax",EXACT,plan);
        drop(c);
        for (id,pilot,rate) in [("quarter",first.character,0.25),("full",second.character,1.0)] {
            db.execute("UPDATE game.characters SET corporation_id=$2,balance=0,station_id=$3,solar_system_id=$4 WHERE character_id=$1",&[&pilot,&corp,&agent.station_id,&agent.system_id]).await.unwrap();
            db.execute("UPDATE game.corporations SET tax_rate=$2 WHERE corporation_id=$1",&[&corp,&rate]).await.unwrap();
            let (mut c,_peer) = client(db.clone(),pilot).await;
            c.session.apply(vec![("corpid",Value::Int(corp)),("stationid",Value::Int(agent.station_id)),("solarsystemid2",Value::Int(agent.system_id))]);
            let fit = Fit::load_character_at(&db,c.sde.clone(),pilot,now).await.unwrap();
            super::super::offer_arc(&c,&agent,mission_id,&fit.dogma,now).await.unwrap();
            let kwargs = Value::None;
            let bind = Value::Int(agent.id);
            let accept_args = [Value::Int(super::super::super::ACT_ACCEPT)];
            let accept = Call { request:None,service:"agentMgr",method:"DoAction",args:&accept_args,kwargs:&kwargs,bound:true,bind_params:Some(&bind) };
            crate::services::dispatch(&mut c,&accept).await.unwrap();
            let mission = super::super::mission_with(&c,agent.id).await.unwrap().unwrap();
            assert_eq!((mission.reward_isk as f64,mission.bonus_isk as f64),(gross,bonus));
            c.world.system(agent.system_id).await.unwrap();
            super::super::super::sites::force_clear(&c,agent.id,agent.system_id).await.unwrap();
            let (sender,mut notices) = tokio::sync::mpsc::unbounded_channel();
            c.world.register_pilot(pilot,sender);
            let complete_args = [Value::Int(super::super::super::ACT_COMPLETE)];
            let complete = Call {args:&complete_args,..accept};
            crate::services::dispatch(&mut c,&complete).await.unwrap();
            let actual = evidence.call(&mut c,id,"account","GetTransactions",&args,None).await.unwrap();
            let rows = actual.items().unwrap();
            assert_eq!(rows.len(),2);
            for (row,kind,amount,balance) in [(&rows[0],BONUS,bonus*(1.0-rate),(gross+bonus)*(1.0-rate)),(&rows[1],REWARD,gross*(1.0-rate),gross*(1.0-rate))] {
                assert_eq!(value_field(row,"entryTypeID"),Some(&Value::Int(i64::from(kind))));
                assert_eq!(value_field(row,"amount"),Some(&Value::Float(amount)));
                assert_eq!(value_field(row,"balance"),Some(&Value::Float(balance)));
            }
            let notices:Vec<_> = std::iter::from_fn(||notices.try_recv().ok()).collect();
            assert!(notices.iter().any(|(event,_)|event=="OnAccountChange"));
            assert!(super::super::finish(&mut c,&mission,&agent,None).await.is_err());
            let count:i64 = db.query_one("SELECT count(*) AS count FROM game.wallet_journal j JOIN game.wallet_accounts a ON a.account_id=j.account_id WHERE a.owner_id=$1",&[&pilot]).await.unwrap().get("count");
            assert_eq!(count,2);
            let taxes:i64 = db.query_one("SELECT count(*) AS count FROM game.wallet_journal j JOIN game.wallet_accounts a ON a.account_id=j.account_id WHERE a.owner_id=$1 AND j.actor_id=$2 AND j.entry_type_id=ANY($3)",&[&corp,&pilot,&vec![REWARD_TAX,BONUS_TAX]]).await.unwrap().get("count");
            assert_eq!(taxes,2);
            let net = infinity_economy::wallets::balance(&db,pilot).await.unwrap().cents();
            let tax = db.query_one("SELECT sum(j.amount)::text AS amount FROM game.wallet_journal j JOIN game.wallet_accounts a ON a.account_id=j.account_id WHERE a.owner_id=$1 AND j.actor_id=$2 AND j.entry_type_id=ANY($3)",&[&corp,&pilot,&vec![REWARD_TAX,BONUS_TAX]]).await.unwrap().get::<_,String>("amount");
            let tax = infinity_core::isk::IskAmount::parse_decimal(&tax).unwrap().cents();
            evidence.state(id,financial_state(net,tax,net,count,taxes));
        }
        evidence.finish();
    }).await;
    fixture::cleanup_corporation(&db,corp,&[first.character,second.character],0).await.unwrap();
    fixture::cleanup(&db,first).await.unwrap();
    fixture::cleanup(&db,second).await.unwrap();
    result.unwrap();
}
