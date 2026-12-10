//! Real recruitment RPC flows: fees, filter semantics, editing and primary refusals.
use crate::{client::Client,db::Db,services::tests::{self,fixture,organization_capture}};
use infinity_core::consts::{ACCOUNT_CASH,ROLE_DIRECTOR};
use infinity_service::call::{Call,CallError,CallResult};
use infinity_storage::dao::corporations::recruitment as dao;
use marshal::Value;

async fn rpc(c:&mut Client,method:&str,args:&[Value],kwargs:Value)->CallResult {
    let call=Call{request:None,service:"corpRecProxy",method,args,kwargs:&kwargs,bound:false,bind_params:None};
    crate::services::dispatch(c,&call).await.map(|v|marshal::loads(&marshal::dumps(&v)).unwrap())
}
fn empty()->Value{Value::dict::<&str>([])}
fn create_args(recruiter:i64)->Vec<Value>{vec![Value::Int(2),Value::Int((1<<40)|(1<<44)|(1<<12)),Value::None,Value::unicode("\u{8de8}\u{5348}\u{591c}\u{7684}\u{63a2}\u{7d22}\u{56e2}\u{961f}"),Value::list([Value::Int(recruiter)]),Value::unicode("\u{4e2d}\u{6587}\u{62db}\u{52df}"),Value::Int((1<<23)|1),Value::Int(100),Value::Int(1<<34)]}
fn filters()->Vec<Value>{vec![Value::Int((1<<40)|(1<<44)|(1<<25)),Value::None,Value::Bool(false),Value::Bool(false),Value::Int(100),Value::Int(0),Value::Int(10),Value::Float(1.0),Value::Float(1.0),Value::Int((1<<23)|1),Value::Int(1<<34)]}
async fn balance(db:&Db,corp:i64,key:i32)->i128{fixture::isk_cents(infinity_economy::wallets::corp_balance(db,corp,key).await.unwrap())}
async fn cleanup(db:&Db,corp:i64,people:&[fixture::Fixture]){
    db.execute("DELETE FROM game.corp_recruitment_ads WHERE corporation_id=$1",&[&corp]).await.unwrap();
    fixture::cleanup_corporation(db,corp,&people.iter().map(|p|p.character).collect::<Vec<_>>(),0).await.unwrap();
    for person in people{fixture::cleanup(db,*person).await.unwrap();}
}

#[tokio::test]
#[ignore="requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn recruitment_create_search_edit_delete_preserves_fees_and_filters(){
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo=fixture::create(&db).await.unwrap();let recruiter=fixture::create(&db).await.unwrap();
    let corp=fixture::create_corporation(&db,ceo.character,1).await.unwrap();
    fixture::assign_corporation(&db,ceo.character,corp,ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db,recruiter.character,corp,0).await.unwrap();
    let alliance:i64=db.query_one("INSERT INTO game.alliances(name,short_name,executor_corp_id,creator_corp_id,creator_char_id,created) VALUES('recruitment-' || nextval('game.alliances_alliance_id_seq')::text,'R' || currval('game.alliances_alliance_id_seq')::text,$1,$1,$2,1) RETURNING alliance_id",&[&corp,&ceo.character]).await.unwrap().get("alliance_id");
    db.execute("UPDATE game.corporations SET alliance_id=$2,friendly_fire=true WHERE corporation_id=$1",&[&corp,&alliance]).await.unwrap();
    db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,10000000),($1,$3,10000000)",&[&corp,&ACCOUNT_CASH,&(ACCOUNT_CASH+1)]).await.unwrap();
    let copy=db.clone();
    let result=tokio::spawn(async move{
        let (mut c,_peer)=tests::client(copy.clone(),ceo.character).await;
        fixture::organization_content(&c.db,&c.sde,&c.world).await;
        c.session.apply(vec![("corpid",Value::Int(corp)),("corpAccountKey",Value::Int(i64::from(ACCOUNT_CASH+1)))]);
        let personal=infinity_economy::wallets::balance(&copy,ceo.character).await.unwrap();
        let before=balance(&copy,corp,ACCOUNT_CASH+1).await;
        assert_eq!(rpc(&mut c,"CreateRecruitmentAd",&create_args(recruiter.character),empty()).await.unwrap(),Value::None);
        assert_eq!(before-balance(&copy,corp,ACCOUNT_CASH+1).await,100_000_000);
        assert_eq!(balance(&copy,corp,ACCOUNT_CASH).await,1_000_000_000);
        assert_eq!(personal,infinity_economy::wallets::balance(&copy,ceo.character).await.unwrap());
        let ad=dao::ads(&copy,corp,None).await.unwrap().remove(0);let id=ad.id;
        let management=rpc(&mut c,"GetRecruitmentAdsForCorporation",&[],empty()).await.unwrap();
        assert_eq!(management.items().unwrap().len(),1);
        organization_capture::record("recruitment_flow","recruitment.management",&management,serde_json::json!({"charid":ceo.character,"corpid":corp}),serde_json::json!({"adID":id}),None);
        let single=rpc(&mut c,"GetRecruitmentAd",&[Value::Int(corp),Value::Int(id)],empty()).await.unwrap();
        assert_ne!(single,Value::None);
        let contacts=rpc(&mut c,"GetRecruiters",&[Value::Int(id)],empty()).await.unwrap();
        assert_eq!(contacts,Value::list([Value::Int(recruiter.character)]));
        let mut f=filters();
        let search=rpc(&mut c,"SearchCorpAds",&f,empty()).await.unwrap();
        let pair=search.items().unwrap().iter().find(|v|v.items().unwrap()[1]==single).unwrap();
        let grade=pair.items().unwrap()[0].as_float().unwrap();
        assert!((grade-(100.0*(2.0/3.0+1.0+1.0)/3.0)).abs()<0.000001);
        assert_eq!(rpc(&mut c,"SearchCorpAds",&f,empty()).await.unwrap(),search);
        let mut no_preference=f.clone();for index in [0,9,10]{no_preference[index]=Value::Int(0);}
        let unranked=rpc(&mut c,"SearchCorpAds",&no_preference,empty()).await.unwrap();
        let exact=unranked.items().unwrap().iter().find(|v|v.items().unwrap()[1]==single).unwrap();
        assert_eq!(exact.items().unwrap()[0],Value::Float(100.0));
        let public=rpc(&mut c,"GetRecruitmentAdsByCorpID",&[Value::Int(corp)],empty()).await.unwrap();
        assert_eq!(public,management);
        organization_capture::record("recruitment_flow","recruitment",&search,serde_json::json!({"charid":ceo.character,"corpid":corp}),serde_json::json!({"rows":[{"grade":grade,"advert":{"adID":id,"corporationID":corp,"allianceID":alliance,"channelID":null,"title":ad.title,"description":ad.description,"typeMask":ad.types,"langMask":null,"otherMask":ad.other,"hourMask1":ad.hours,"minSP":ad.sp,"memberCount":ad.members,"createDateTime":ad.created,"expiryDateTime":ad.expires}}]}),None);
        // Each hard boundary and each mask actually excludes this advert, not unrelated rows.
        for (index,value) in [(0,Value::Int(1<<26)),(1,Value::Int(1<<7)),(2,Value::Bool(true)),(3,Value::Bool(true)),(4,Value::Int(99)),(5,Value::Int(3)),(6,Value::Int(1)),(9,Value::Int(1<<12)),(10,Value::Int(1<<23))] {
            let old=f[index].clone();f[index]=value;
            let rows=rpc(&mut c,"SearchCorpAds",&f,empty()).await.unwrap();
            assert!(rows.items().unwrap().iter().all(|v|v.items().unwrap()[1]!=single));f[index]=old;
        }
        // Profile and alliance state are live, never copied into the advert.
        db_profile(&mut c,0.25,0.5).await;
        for (index,value) in [(7,Value::Float(0.24)),(8,Value::Float(0.49))] {
            let mut q=f.clone();q[index]=value;let rows=rpc(&mut c,"SearchCorpAds",&q,empty()).await.unwrap();
            assert!(rows.items().unwrap().iter().all(|v|v.items().unwrap()[1]!=single));
        }
        let update=vec![Value::Int(id),Value::Int(ad.types),Value::None,Value::unicode("\u{66f4}\u{65b0}\u{540e}\u{7684}\u{6b63}\u{6587}"),Value::list([Value::Int(recruiter.character)]),Value::unicode("\u{66f4}\u{65b0}\u{540e}\u{7684}\u{6807}\u{9898}"),Value::Int(0),Value::Int(ad.hours)];
        let kwargs=Value::dict([("minSP",Value::Int(100)),("otherMask",Value::Int(1<<34))]);
        let update_call=Call{request:None,service:"corpRecProxy",method:"UpdateRecruitmentAd",args:&update,kwargs:&kwargs,bound:false,bind_params:None};
        let world=c.world.clone();
        infinity_social::corps::corp_rec_proxy::dispatch(&copy,&c.session,&update_call,|v,o:crate::db::outbox::Outbox|{
            let mut observed=crate::db::outbox::Outbox::default();
            observed.append_routed(o,|notification|{
                if let crate::db::outbox::Notification::Pilot{char_id,event,args}=&notification {
                    if *char_id==ceo.character && event=="OnCorporationRecruitmentAdChanged" {
                        organization_capture::record("recruitment_flow","recruitment.notification",&Value::tuple(args.clone()),serde_json::json!({"charid":ceo.character,"corpid":corp}),serde_json::json!({}),Some((event,*char_id)));
                    }
                }
                notification
            });
            crate::db::outbox::dispatch_world(v,observed,&world)
        }).await.unwrap().unwrap();
        assert_eq!(before-balance(&copy,corp,ACCOUNT_CASH+1).await,100_000_000);
        let mut extend=update.clone();extend[6]=Value::Int(1);
        rpc(&mut c,"UpdateRecruitmentAd",&extend,kwargs).await.unwrap();
        assert_eq!(before-balance(&copy,corp,ACCOUNT_CASH+1).await,125_000_000);
        let (mut relog,_)=tests::client(copy.clone(),ceo.character).await;relog.session.apply(vec![("corpid",Value::Int(corp))]);
        let restored=rpc(&mut relog,"GetRecruitmentAd",&[Value::Int(corp),Value::Int(id)],empty()).await.unwrap();assert_ne!(restored,single);
        let kick_args=[Value::Int(recruiter.character)];let kick_kwargs=empty();let binding=Value::Int(corp);
        crate::services::dispatch(&mut c,&Call{request:None,service:"corpRegistry",method:"KickOutMember",args:&kick_args,kwargs:&kick_kwargs,bound:true,bind_params:Some(&binding)}).await.unwrap();
        assert_eq!(rpc(&mut c,"GetRecruiters",&[Value::Int(id)],empty()).await.unwrap(),Value::list([]));
        let recruiter_rows:i64=copy.query_one("SELECT count(*) AS count FROM game.corp_recruitment_recruiters WHERE ad_id=$1",&[&id]).await.unwrap().get("count");
        assert_eq!(recruiter_rows,0);
        rpc(&mut c,"DeleteRecruitmentAd",&[Value::Int(id)],empty()).await.unwrap();
        assert_eq!(rpc(&mut c,"GetRecruitmentAd",&[Value::Int(corp),Value::Int(id)],empty()).await.unwrap(),Value::None);
        assert_eq!(before-balance(&copy,corp,ACCOUNT_CASH+1).await,125_000_000);
    }).await;
    db.execute("UPDATE game.corporations SET alliance_id=NULL WHERE corporation_id=$1",&[&corp]).await.unwrap();
    db.execute("DELETE FROM game.alliances WHERE alliance_id=$1",&[&alliance]).await.unwrap();
    cleanup(&db,corp,&[ceo,recruiter]).await;result.unwrap();
}
async fn db_profile(c:&mut Client,isk:f64,lp:f64){
    let args=[Value::unicode(""),Value::unicode(""),Value::Float(isk),Value::Bool(true),Value::Float(lp)];
    let kwargs=empty();let bind=Value::Int(c.session.int("corpid").unwrap());
    crate::services::dispatch(c,&Call{request:None,service:"corpRegistry",method:"UpdateCorporation",args:&args,kwargs:&kwargs,bound:true,bind_params:Some(&bind)}).await.unwrap();
}

#[tokio::test]
#[ignore="requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn recruitment_refuses_member_and_insufficient_corporate_funds(){
    crate::tests::init_config();let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let ceo=fixture::create(&db).await.unwrap();let member=fixture::create(&db).await.unwrap();
    let corp=fixture::create_corporation(&db,ceo.character,1).await.unwrap();
    fixture::assign_corporation(&db,ceo.character,corp,ROLE_DIRECTOR).await.unwrap();fixture::assign_corporation(&db,member.character,corp,0).await.unwrap();
    db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,1)",&[&corp,&ACCOUNT_CASH]).await.unwrap();
    let copy=db.clone();let result=tokio::spawn(async move{
        for actor in [member.character,ceo.character]{
            let(mut c,_)=tests::client(copy.clone(),actor).await;fixture::organization_content(&c.db,&c.sde,&c.world).await;
            c.session.apply(vec![("corpid",Value::Int(corp)),("corpAccountKey",Value::Int(i64::from(ACCOUNT_CASH)))]);
            assert!(matches!(rpc(&mut c,"CreateRecruitmentAd",&create_args(member.character),empty()).await,Err(CallError::User{..})));
            assert!(dao::ads(&copy,corp,None).await.unwrap().is_empty());assert_eq!(balance(&copy,corp,ACCOUNT_CASH).await,100);
        }
    }).await;cleanup(&db,corp,&[ceo,member]).await;result.unwrap();
}
