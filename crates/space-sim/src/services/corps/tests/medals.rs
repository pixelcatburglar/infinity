//! Actual corporationSvc medal confirmation, award, privacy and wallet flows.
use marshal::Value;
use infinity_service::{call::{Call,CallError,CallResult},values::value_field};
use crate::services::tests::{self,fixture,organization_capture};

async fn call(client: &mut crate::client::Client, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service:"corporationSvc",method,args,kwargs:&kwargs,bound:false,bind_params:None };
    let response = crate::services::dispatch(client,&call).await?;
    Ok(marshal::loads(&marshal::dumps(&response)).unwrap())
}
fn rows(value:&Value)->&[Value] { value_field(value,"lines").unwrap().items().unwrap() }
fn confirmed(error:CallError,expected:&str) { assert!(matches!(error,CallError::User{msg,..} if msg==expected)); }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn medals_confirm_award_visibility_and_conserve_wallet() {
    use infinity_core::{consts::{ACCOUNT_CASH,ROLE_DIRECTOR},isk::IskAmount};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let manager = fixture::create(&db).await.unwrap();
    let recipient = fixture::create(&db).await.unwrap();
    let outsider = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db,manager.character,60000001).await.unwrap();
    db.execute("UPDATE game.characters SET corporation_id=$1,corp_roles=CASE WHEN character_id=$3 THEN $4::bigint ELSE 0 END WHERE character_id=ANY($2)", &[&corp,&&[manager.character,recipient.character][..],&manager.character,&ROLE_DIRECTOR]).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=60000001 WHERE character_id=$1",&[&recipient.character]).await.unwrap();
    db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,20000000)",&[&corp,&ACCOUNT_CASH]).await.unwrap();
    let test_db=db.clone();
    let result=tokio::spawn(async move {
        let (mut issuer,_issuer_peer)=tests::client(test_db.clone(),manager.character).await;
        issuer.session.apply(vec![("corpid",Value::Int(corp)),("corpAccountKey",Value::Int(i64::from(ACCOUNT_CASH)))]);
        let (mut receiver,_receiver_peer)=tests::client(test_db.clone(),recipient.character).await;
        let (mut third,_third_peer)=tests::client(test_db.clone(),outsider.character).await;
        let (tx,mut notices)=tokio::sync::mpsc::unbounded_channel();
        issuer.world.register_pilot(manager.character,tx.clone());
        issuer.world.register_pilot(recipient.character,tx);
        let layers=Value::list([
            Value::list([Value::Int(1),Value::str("Caldari.1_1"),Value::Int(4294967295)]),
            Value::list([Value::Int(2),Value::str("Star.1_1"),Value::Int(-1)]),
        ]);
        let mut create=vec![Value::unicode("\u{4f18}\u{79c0}\u{98de}\u{884c}\u{5458}"),Value::unicode("\u{8868}\u{5f70}\u{98de}\u{884c}\u{5458}\u{5bf9}\u{519b}\u{56e2}\u{4f5c}\u{51fa}\u{7684}\u{8d21}\u{732e}\u{3002}"),layers];
        confirmed(call(&mut issuer,"CreateMedal",&create).await.unwrap_err(),infinity_core::messages::MSG_CONFIRM_CREATING_MEDAL);
        assert!(rows(&call(&mut issuer,"GetAllCorpMedals",&[Value::Int(corp)]).await.unwrap().items().unwrap()[0]).is_empty());
        assert!(notices.try_recv().is_err());
        let initial=IskAmount::from_whole_isk(20_000_000).unwrap();
        assert_eq!(infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap(),initial);
        create.push(Value::Bool(true)); call(&mut issuer,"CreateMedal",&create).await.unwrap();
        let all=call(&mut issuer,"GetAllCorpMedals",&[Value::Int(corp)]).await.unwrap();
        let medal=rows(&all.items().unwrap()[0])[0].items().unwrap()[0].as_int().unwrap();
        let created_notices:Vec<_>=std::iter::from_fn(||notices.try_recv().ok()).collect();
        assert!(created_notices.iter().any(|(event,args)|event=="OnCorporationMedalAdded" && args==&vec![Value::Int(medal)]));
        organization_capture::record("medals_confirm_award_visibility_and_conserve_wallet","medals-graphics",&all,serde_json::json!({"charid":manager.character,"corpid":corp}),serde_json::json!({"medalID":medal,"part":1,"rows":[{"medalID":medal,"part":1,"graphic":"Caldari.1_1","color":4294967295_i64}]}),None);
        let mut award=vec![Value::Int(medal),Value::list([Value::Int(recipient.character)]),Value::unicode("\u{611f}\u{8c22}\u{4f60}\u{7684}\u{8d21}\u{732e}")];
        let pre_award=infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap();
        confirmed(call(&mut issuer,"GiveMedalToCharacters",&award).await.unwrap_err(),infinity_core::messages::MSG_CONFIRM_GIVING_MEDAL);
        assert!(rows(&call(&mut receiver,"GetMedalsReceived",&[Value::Int(recipient.character)]).await.unwrap().items().unwrap()[0]).is_empty());
        assert_eq!(infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap(),pre_award);
        assert!(notices.try_recv().is_err());
        award.push(Value::Bool(true)); call(&mut issuer,"GiveMedalToCharacters",&award).await.unwrap();
        assert!(std::iter::from_fn(||notices.try_recv().ok()).any(|(event,args)|event=="OnMedalIssued" && args.is_empty()));
        let own=call(&mut receiver,"GetMedalsReceived",&[Value::Int(recipient.character)]).await.unwrap();
        assert_eq!(rows(&own.items().unwrap()[0]).len(),1);
        organization_capture::record("medals_confirm_award_visibility_and_conserve_wallet","medals-received",&own,serde_json::json!({"charid":recipient.character,"corpid":corp}),serde_json::json!({"medalID":medal,"rows":[{"medalID":medal,"title":"\u{4f18}\u{79c0}\u{98de}\u{884c}\u{5458}","description":"\u{8868}\u{5f70}\u{98de}\u{884c}\u{5458}\u{5bf9}\u{519b}\u{56e2}\u{4f5c}\u{51fa}\u{7684}\u{8d21}\u{732e}\u{3002}","status":2,"issuerID":manager.character,"reason":"\u{611f}\u{8c22}\u{4f60}\u{7684}\u{8d21}\u{732e}"}]}),None);
        assert!(rows(&call(&mut third,"GetMedalsReceived",&[Value::Int(recipient.character)]).await.unwrap().items().unwrap()[0]).is_empty());
        assert!(rows(&call(&mut third,"GetRecipientsOfMedal",&[Value::Int(medal)]).await.unwrap()).is_empty());
        assert!(call(&mut third,"SetMedalStatus",&[Value::Dict(vec![(Value::Int(medal),Value::Int(3))])]).await.is_err());
        call(&mut receiver,"SetMedalStatus",&[Value::Dict(vec![(Value::Int(medal),Value::Int(3))])]).await.unwrap();
        call(&mut issuer,"GiveMedalToCharacters",&award).await.unwrap();
        assert_eq!(rows(&call(&mut third,"GetRecipientsOfMedal",&[Value::Int(medal)]).await.unwrap()).len(),2);
        let details=call(&mut third,"GetMedalDetails",&[Value::Int(medal)]).await.unwrap();
        organization_capture::record("medals_confirm_award_visibility_and_conserve_wallet","medals-details",&details,serde_json::json!({"charid":outsider.character}),serde_json::json!({"medalID":medal,"fields":{"medalID":medal,"ownerID":corp,"numberOfRecipients":2,"title":"\u{4f18}\u{79c0}\u{98de}\u{884c}\u{5458}","description":"\u{8868}\u{5f70}\u{98de}\u{884c}\u{5458}\u{5bf9}\u{519b}\u{56e2}\u{4f5c}\u{51fa}\u{7684}\u{8d21}\u{732e}\u{3002}"}}),None);
        let before=infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap();
        let bad=[Value::Int(medal),Value::list([Value::Int(recipient.character),Value::Int(outsider.character)]),Value::unicode("\u{975e}\u{6cd5}\u{6279}\u{91cf}"),Value::Bool(true)];
        assert!(call(&mut issuer,"GiveMedalToCharacters",&bad).await.is_err());
        assert!(call(&mut third,"GiveMedalToCharacters",&award).await.is_err());
        assert_eq!(infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap(),before);
        let rules=&infinity_config::game().corporations;
        let spent=IskAmount::from_whole_isk(i128::from(rules.medal_creation_fee)+2*i128::from(rules.medal_award_fee)).unwrap();
        assert_eq!(before,initial.checked_sub(spent).unwrap());
        call(&mut receiver,"SetMedalStatus",&[Value::Dict(vec![(Value::Int(medal),Value::Int(1))])]).await.unwrap();
        call(&mut issuer,"GiveMedalToCharacters",&award).await.unwrap();
        assert!(rows(&call(&mut third,"GetRecipientsOfMedal",&[Value::Int(medal)]).await.unwrap()).is_empty());
        let restored=call(&mut receiver,"GetMedalsReceived",&[Value::Int(recipient.character)]).await.unwrap();
        assert_eq!(rows(&restored.items().unwrap()[0]).len(),3);
        assert!(rows(&restored.items().unwrap()[0]).iter().all(|row|row.items().unwrap()[3]==Value::Int(2)));
        let one_award=IskAmount::from_whole_isk(i128::from(rules.medal_award_fee)).unwrap();
        assert_eq!(infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap(),before.checked_sub(one_award).unwrap());
        // A real departure must not remove privacy control over already-earned medals.
        let kwargs=Value::Dict(vec![]); let binding=Value::Int(corp);
        let leave_args=[Value::Int(recipient.character)];
        let leave=Call{request:None,service:"corpRegistry",method:"KickOutMember",args:&leave_args,kwargs:&kwargs,bound:true,bind_params:Some(&binding)};
        crate::services::dispatch(&mut issuer,&leave).await.unwrap();
        call(&mut receiver,"SetMedalStatus",&[Value::Dict(vec![(Value::Int(medal),Value::Int(1))])]).await.unwrap();
        assert!(rows(&call(&mut third,"GetRecipientsOfMedal",&[Value::Int(medal)]).await.unwrap()).is_empty());
        call(&mut receiver,"SetMedalStatus",&[Value::Dict(vec![(Value::Int(medal),Value::Int(3))])]).await.unwrap();
        assert_eq!(rows(&call(&mut third,"GetRecipientsOfMedal",&[Value::Int(medal)]).await.unwrap()).len(),3);
    }).await;
    db.execute("DELETE FROM game.corp_medal_visibility WHERE medal_id IN(SELECT medal_id FROM game.corp_medals WHERE corporation_id=$1)",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_medal_awards WHERE medal_id IN(SELECT medal_id FROM game.corp_medals WHERE corporation_id=$1)",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_medal_graphics WHERE medal_id IN(SELECT medal_id FROM game.corp_medals WHERE corporation_id=$1)",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.corp_medals WHERE corporation_id=$1",&[&corp]).await.unwrap();
    fixture::cleanup_corporation(&db,corp,&[manager.character,recipient.character],0).await.unwrap();
    fixture::cleanup(&db,manager).await.unwrap(); fixture::cleanup(&db,recipient).await.unwrap(); fixture::cleanup(&db,outsider).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn medal_insufficient_corporate_funds_create_nothing() {
    use infinity_core::consts::{ACCOUNT_CASH,ROLE_DIRECTOR};
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner=fixture::create(&db).await.unwrap();
    let corp=fixture::create_corporation(&db,owner.character,60000001).await.unwrap();
    fixture::assign_corporation(&db,owner.character,corp,ROLE_DIRECTOR).await.unwrap();
    db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,0)",&[&corp,&ACCOUNT_CASH]).await.unwrap();
    let test_db=db.clone();
    let result=tokio::spawn(async move {
        let (mut client,_peer)=tests::client(test_db.clone(),owner.character).await;
        client.session.apply(vec![("corpid",Value::Int(corp)),("corpAccountKey",Value::Int(i64::from(ACCOUNT_CASH)))]);
        let (tx,mut notices)=tokio::sync::mpsc::unbounded_channel();
        client.world.register_pilot(owner.character,tx);
        let mut args=vec![Value::unicode("\u{4f18}\u{79c0}\u{6210}\u{5458}"),Value::unicode("\u{8fd9}\u{679a}\u{52cb}\u{7ae0}\u{8868}\u{5f70}\u{519b}\u{56e2}\u{6210}\u{5458}\u{7684}\u{8d21}\u{732e}\u{3002}"),Value::list([
            Value::list([Value::Int(1),Value::str("Caldari.1_1"),Value::Int(-1)]),
            Value::list([Value::Int(2),Value::str("Star.1_1"),Value::Int(-1)]),
        ])];
        confirmed(call(&mut client,"CreateMedal",&args).await.unwrap_err(),infinity_core::messages::MSG_CONFIRM_CREATING_MEDAL);
        args.push(Value::Bool(true));
        confirmed(call(&mut client,"CreateMedal",&args).await.unwrap_err(),infinity_core::messages::MSG_NOT_ENOUGH_MONEY);
        let all=call(&mut client,"GetAllCorpMedals",&[Value::Int(corp)]).await.unwrap();
        assert!(all.items().unwrap().iter().all(|part|rows(part).is_empty()));
        assert!(notices.try_recv().is_err());
        assert_eq!(infinity_economy::wallets::corp_balance(&test_db,corp,ACCOUNT_CASH).await.unwrap(),infinity_core::isk::IskAmount::ZERO);
    }).await;
    fixture::cleanup_corporation(&db,corp,&[owner.character],0).await.unwrap();
    fixture::cleanup(&db,owner).await.unwrap();
    result.unwrap();
}
