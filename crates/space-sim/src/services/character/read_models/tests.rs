//! Three bounded root-dispatch scenarios for profile, paperdoll and combat-log clients.
//! Uses shared durable character fixtures and the existing Crimewatch settlement
//! producer, never inserts or edits killmail rows. Initial malformed appearance is
//! authored input to the stored-blob boundary, not a partially deleted transaction.
//! No GUI rendering, weapon simulation or new loss producer is introduced here.
use crate::services::tests::fixture;
use infinity_service::call::CallError;
use infinity_storage::dao;
use marshal::Value;
use serde_json::{json, Value as Json};
#[path = "capture.rs"]
mod capture;
use capture::{Capture, Step};

async fn selected(db: &crate::db::Db, f: fixture::Fixture, corp: i64) -> (crate::client::Client, tokio::net::TcpStream) {
    let (mut client, peer) = crate::services::tests::client(db.clone(), f.character).await;
    client.login.user_id = f.account;
    client.session.apply(vec![("userid",Value::Int(f.account)),("corpid",Value::Int(corp))]);
    (client, peer)
}
fn ids(values: &[i64]) -> Vec<Value> { vec![Value::list(values.iter().copied().map(Value::Int))] }
fn organization(corp: i64, alliance: Option<i64>) -> Json { json!({"corporationID":corp,"allianceID":alliance,"warFactionID":null}) }
async fn alliance(db: &crate::db::Db, corp: i64, ceo: i64) -> i64 {
    let name = format!("read-model-{corp}");
    let id = dao::alliances::create(db,&name,&name,"","",corp,ceo,1).await.unwrap();
    assert_eq!(dao::alliances::set_corporation_alliance(db,corp,Some(id),1).await.unwrap(),1);
    id
}
async fn remove_alliance(db: &crate::db::Db, corp: i64, alliance: i64) {
    dao::alliances::set_corporation_alliance(db,corp,None,0).await.unwrap();
    db.execute("DELETE FROM game.alliances WHERE alliance_id=$1", &[&alliance]).await.unwrap();
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn appearance_org() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let me = fixture::create(&db).await.unwrap();
    let empty = fixture::create(&db).await.unwrap();
    let deleted = fixture::create(&db).await.unwrap();
    let corrupt = fixture::create(&db).await.unwrap();
    let npc = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db,me.character,1).await.unwrap();
    fixture::assign_corporation(&db,me.character,corp,0).await.unwrap();
    let ally = alliance(&db,corp,me.character).await;
    // An unknown positive identity cannot collide with fixture allocation.
    let unknown = db.query_one("SELECT nextval('game.characters_character_id_seq') AS id",&[]).await.unwrap().get::<_,i64>("id");
    let sde = crate::tests::shared_sde(&db).await;
    let npc_character = sde.missions.steps().find(|step|step.agent > 0).expect("SDE epic-arc NPC agent").agent;
    assert!(db.query_opt("SELECT character_id FROM game.characters WHERE character_id=$1",&[&npc_character]).await.unwrap().is_none());
    // paperDollDefinitions namedtuple rows retain native NewObj construction.
    let sculpting = Value::NewObj {
        data: Box::new(Value::tuple([Value::tuple([
            Value::global("eve.common.script.paperDoll.paperDollDefinitions.SculptingRow"),
            Value::Int(1), Value::None, Value::Float(0.25), Value::None,
        ])])), list: vec![], dict: vec![],
    };
    let modifier = Value::NewObj {
        data: Box::new(Value::tuple([Value::tuple([
            Value::global("eve.common.script.paperDoll.paperDollDefinitions.ModifierRow"),
            Value::Int(2), Value::Int(3), Value::None,
        ])])), list: vec![], dict: vec![],
    };
    let doll = Value::dict([
        ("colors",Value::list([Value::Int(4),Value::Float(0.5)])),
        ("label",Value::unicode("appearance fixture")),
        ("sculpting",Value::list([sculpting])),
        ("modifiers",Value::list([modifier])),
    ]);
    // Independent authored oracle, not the raw stored doll or a normalization helper.
    let normalized = json!({"colors":[4,0.5],"label":"appearance fixture",
        "sculpting":[[1,0.0,0.25,0.0]],"modifiers":[[2,3,0]]});
    dao::characters::social::store_doll(&db,me.character,me.account,&marshal::dumps(&doll),&marshal::dumps(&Value::unicode("not appearance"))).await.unwrap();
    dao::characters::social::store_doll(&db,npc.character,npc.account,&marshal::dumps(&Value::None),&marshal::dumps(&Value::None)).await.unwrap();
    dao::characters::social::store_doll(&db,deleted.character,deleted.account,&marshal::dumps(&doll),&marshal::dumps(&Value::None)).await.unwrap();
    db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1",&[&deleted.character]).await.unwrap();
    let malformed = vec![0xff_u8];
    dao::characters::social::store_doll(&db,corrupt.character,corrupt.account,&malformed,&marshal::dumps(&Value::None)).await.unwrap();
    let decode_error = marshal::loads(&malformed).unwrap_err();
    let corrupt_message = format!("appearance of {}: {decode_error:?}",corrupt.character);
    let mut batch = serde_json::Map::new();
    batch.insert(me.character.to_string(),normalized.clone());
    for id in [empty.character,deleted.character,npc.character,npc_character,unknown] { batch.insert(id.to_string(),Json::Null); }
    let requested = [me.character,empty.character,deleted.character,npc.character,npc_character,unknown,me.character];
    let mut org = serde_json::Map::new();
    org.insert(me.character.to_string(),organization(corp,Some(ally)));
    for id in [empty.character,npc.character] { org.insert(id.to_string(),organization(1,None)); }
    let mut changed = org.clone(); changed.insert(me.character.to_string(),organization(1,None));
    let steps = vec![
        Step::ok("batch","paperDollServer","GetPaperDollDataBatch",ids(&requested),Json::Object(batch)),
        Step::ok("single","paperDollServer","GetPaperDollData",vec![Value::Int(me.character)],normalized),
        Step::ok("single-deleted","paperDollServer","GetPaperDollData",vec![Value::Int(deleted.character)],Json::Null),
        Step::ok("single-null","paperDollServer","GetPaperDollData",vec![Value::Int(empty.character)],Json::Null),
        Step::ok("single-npc","paperDollServer","GetPaperDollData",vec![Value::Int(npc_character)],Json::Null),
        Step::ok("single-unknown","paperDollServer","GetPaperDollData",vec![Value::Int(unknown)],Json::Null),
        Step::ok("organizations","charMgr","GetOrganizationInfoForCharacters",ids(&requested),Json::Object(org)),
        Step::ok("organizations-changed","charMgr","GetOrganizationInfoForCharacters",ids(&requested),Json::Object(changed)),
        Step::refusal("corrupt-batch","paperDollServer","GetPaperDollDataBatch",ids(&[corrupt.character]),"RuntimeError",&corrupt_message),
        Step::refusal("corrupt-single","paperDollServer","GetPaperDollData",vec![Value::Int(corrupt.character)],"RuntimeError",&corrupt_message),
    ];
    let mut capture = Capture::freeze("appearance_org",&steps);
    let (mut client,_peer) = selected(&db,me,corp).await;
    let result = tokio::spawn(async move {
        for step in &steps {
            if step.id == "organizations-changed" { fixture::assign_corporation(&client.db,me.character,1,0).await.unwrap(); }
            capture.call(&mut client,step).await;
        }
        capture.finish();
    }).await;
    remove_alliance(&db,corp,ally).await;
    fixture::cleanup_corporation(&db,corp,&[me.character],0).await.unwrap();
    for f in [me,empty,deleted,corrupt,npc] { fixture::cleanup(&db,f).await.unwrap(); }
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn dates_private_auth() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let me = fixture::create(&db).await.unwrap();
    let colleague = fixture::create(&db).await.unwrap();
    let foreign = fixture::create(&db).await.unwrap();
    let deleted = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db,me.character,1).await.unwrap();
    let other_corp = fixture::create_corporation(&db,foreign.character,1).await.unwrap();
    fixture::assign_corporation(&db,me.character,corp,0).await.unwrap();
    fixture::assign_corporation(&db,colleague.character,corp,0).await.unwrap();
    fixture::assign_corporation(&db,foreign.character,other_corp,0).await.unwrap();
    // Fixed real TIMESTAMPTZ: nonzero seconds AND fractional microseconds.
    db.execute("UPDATE game.characters SET created_at='2024-02-29 12:34:37.654321+00'::timestamptz WHERE character_id=ANY($1)",&[&&[me.character,colleague.character][..]]).await.unwrap();
    db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1",&[&deleted.character]).await.unwrap();
    let unknown = db.query_one("SELECT nextval('game.characters_character_id_seq') AS id",&[]).await.unwrap().get::<_,i64>("id");
    // Unix seconds for the authored UTC timestamp; fractional ticks are exact.
    let created = infinity_core::consts::FILETIME_UNIX_EPOCH + infinity_core::time::filetime_ticks_from_seconds(1_709_210_077) + 6_543_210;
    let private = |character|json!({"characterID":character,"gender":1,"raceID":1,"createDateTime":created});
    let denied = infinity_core::messages::MSG_CRP_ACCESS_DENIED;
    let steps = vec![
        Step::ok("date","charMgr","GetCharacterCreationDate",vec![],json!({"datetime":[2024,2,29,12,34,37,654321]})),
        Step::ok("private-self","charMgr","GetPrivateInfo",vec![Value::Int(me.character)],private(me.character)),
        Step::ok("private-colleague","charMgr","GetPrivateInfo",vec![Value::Int(colleague.character)],private(colleague.character)),
        Step::refusal("private-foreign","charMgr","GetPrivateInfo",vec![Value::Int(foreign.character)],"UserError",denied),
        Step::refusal("private-deleted","charMgr","GetPrivateInfo",vec![Value::Int(deleted.character)],"UserError",denied),
        Step::refusal("private-unknown","charMgr","GetPrivateInfo",vec![Value::Int(unknown)],"UserError",denied),
        Step::refusal("private-moved","charMgr","GetPrivateInfo",vec![Value::Int(colleague.character)],"UserError",denied),
        Step::ok("private-live-new-corp","charMgr","GetPrivateInfo",vec![Value::Int(colleague.character)],private(colleague.character)),
    ];
    let mut capture = Capture::freeze("dates_private_auth",&steps);
    // Deliberately stale cached corpid; same-corp authorization must use real rows.
    let (mut client,_peer) = selected(&db,me,other_corp).await;
    let result = tokio::spawn(async move {
        for (index,step) in steps.iter().enumerate() {
            if index == 6 { fixture::assign_corporation(&client.db,colleague.character,other_corp,0).await.unwrap(); }
            if index == 7 { fixture::assign_corporation(&client.db,me.character,other_corp,0).await.unwrap(); client.session.apply(vec![("corpid",Value::Int(corp))]); }
            capture.call(&mut client,step).await;
        }
        capture.finish();
    }).await;
    fixture::cleanup_corporation(&db,corp,&[me.character,colleague.character],0).await.unwrap();
    fixture::cleanup_corporation(&db,other_corp,&[foreign.character],0).await.unwrap();
    for f in [me,colleague,foreign,deleted] { fixture::cleanup(&db,f).await.unwrap(); }
    result.unwrap();
}

fn contribution(character: i64, corp: i64, now: i64, hull: i32, weapon: i32, damage: f64) -> crate::space::combat::ContributionEntry {
    crate::space::combat::ContributionEntry {
        attacker_id:character,source_ship_id:None,source_ship_type:Some(hull),weapon_type_id:Some(weapon),damage,last_damage_at:now,illegal:false,
        entity:crate::lua::events::combat::CombatEntity {item_id:character,type_id:hull,incarnation:[0;16],character_id:Some(character),corporation_id:Some(corp),alliance_id:None,faction_id:None},
        exact_damage:Default::default(),
        context:infinity_service::facts::FactContext {corporation_id:Some(corp),alliance_id:None,faction_id:None,ship_id:None,ship_type_id:Some(hull),system_id:None,station_id:None,origin:infinity_service::facts::FactOrigin::Natural},
    }
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn recent_kills_paging() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let me = fixture::create(&db).await.unwrap();
    let other = fixture::create(&db).await.unwrap();
    let assister = fixture::create(&db).await.unwrap();
    let corp = fixture::create_corporation(&db,me.character,1).await.unwrap();
    let enemy = fixture::create_corporation(&db,other.character,1).await.unwrap();
    for f in [me,assister] { fixture::assign_corporation(&db,f.character,corp,0).await.unwrap(); }
    fixture::assign_corporation(&db,other.character,enemy,0).await.unwrap();
    let ally = alliance(&db,corp,me.character).await;
    let sde = crate::tests::shared_sde(&db).await;
    let location = fixture::default_location(&sde);
    let hull = sde.types.iter().find(|t|t.published == Some(true) && t.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && t.type_id != infinity_core::consts::TYPE_CAPSULE).unwrap().type_id;
    let weapon = hull; // Authored settlement input; no weapon-cycle simulation claimed.
    let now = infinity_core::time::filetime_now();
    let war = dao::wars::create(&db,ally,enemy,now-2,now-1).await.unwrap().unwrap();
    dao::wars::activate(&db,war.war_id,now-1,now).await.unwrap().unwrap();
    let mut reports = Vec::new();
    // Eight final kills, eight losses, four assist-only kills, four assets:
    // all three roles have two full independently selected pages.
    for index in 0..24 {
        let mode = index % 6;
        let (victim,victim_corp,killer,killer_corp,assistant,assistant_corp,asset) = match mode {
            0 | 3 => (other.character,enemy,me.character,corp,assister.character,corp,false),
            1 | 4 => (me.character,corp,other.character,enemy,assister.character,corp,false),
            2 => (other.character,enemy,assister.character,corp,me.character,corp,false),
            _ => (me.character,corp,other.character,enemy,assister.character,corp,true),
        };
        let at = now + index;
        let source = crate::services::combat::damage::DamageSource {attacker_id:Some(killer),source_ship_type:Some(hull),weapon_type_id:Some(weapon),..Default::default()};
        let contributions = vec![contribution(killer,killer_corp,at,hull,weapon,20.0),contribution(assistant,assistant_corp,at,hull,weapon,10.0)];
        let source_item = dao::items::creation::positioned(&db,hull,victim,location.system,[0.0;3]).await.unwrap();
        let report: Result<i64,CallError> = db.transaction(|tx,outbox: &mut crate::db::outbox::Outbox| {
            let source = source.clone(); let contributions = contributions.clone();
            Box::pin(async move {
                let prices = infinity_sde::prices::Prices::from_rows(vec![]);
                if asset { crate::services::crimewatch::asset_lost_in(tx,outbox,&prices,location.system,victim,victim_corp,source_item,hull,&vec![],&source,at,&contributions).await }
                else { crate::services::crimewatch::ship_lost_in(tx,outbox,&prices,location.system,victim,victim_corp,source_item,hull,&vec![],&source,at,&contributions,&[],0.0).await.map(|r|r.0) }
            })
        },|id,_|async move {Ok(id)}).await;
        let id = report.unwrap();
        let blob = format!("<doc><attackers><a c={killer} r={killer_corp} s={hull} w={weapon} d=20 t=0.0 /><a c={assistant} r={assistant_corp} s={hull} w={weapon} d=10 t=0.0 /></attackers><items></items></doc>");
        let expected = json!({"killID":id,"killTime":at,"solarSystemID":location.system,"moonID":null,"victimCharacterID":victim,"victimCorporationID":victim_corp,"victimAllianceID":if victim_corp==corp {Some(ally)} else {None},"victimFactionID":null,"victimShipTypeID":hull,"victimDamageTaken":30,"finalCharacterID":killer,"finalCorporationID":killer_corp,"finalAllianceID":if killer_corp==corp {Some(ally)} else {None},"finalFactionID":null,"finalShipTypeID":hull,"finalWeaponTypeID":weapon,"finalDamageDone":20,"finalSecurityStatus":0.0,"iskLost":0.0,"warID":war.war_id,"killBlob":blob});
        reports.push((id,victim,killer,asset,expected));
    }
    // Freeze independent full expectations before any read operation or live change.
    let page = |character: i64, before: Option<i64>| {
        let mut rows = Vec::new();
        for final_branch in [true,false] {
            rows.extend(reports.iter().rev().filter(|(id,v,k,asset,_)| !asset && before.is_none_or(|b|*id<b) && if final_branch {*k==character} else {*v==character}).take(2).cloned());
        }
        rows.sort_by_key(|r|std::cmp::Reverse(r.0)); rows.dedup_by_key(|r|r.0);
        rows
    };
    let first = page(me.character,None);
    assert_eq!(first.len(),4);
    let cursor = first.last().unwrap().0;
    let second = page(me.character,Some(cursor));
    assert_eq!(second.len(),4);
    let assist_first = page(assister.character,None);
    let victim_first = page(other.character,None);
    let assist_cursor = assist_first.last().unwrap().0;
    let assist_second = page(assister.character,Some(assist_cursor));
    let victim_cursor = victim_first.last().unwrap().0;
    let victim_second = page(other.character,Some(victim_cursor));
    assert_eq!((assist_first.len(),assist_second.len()),(2,2));
    assert_eq!((victim_first.len(),victim_second.len()),(4,4));
    let steps = vec![
        Step::ok("mixed-first","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::None],json!(first.iter().map(|r|&r.4).collect::<Vec<_>>())),
        Step::ok("mixed-second","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::Int(cursor)],json!(second.iter().map(|r|&r.4).collect::<Vec<_>>())),
        Step::ok("assister-final-only","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::None],json!(assist_first.iter().map(|r|&r.4).collect::<Vec<_>>())),
        Step::ok("other-final-victim","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::None],json!(victim_first.iter().map(|r|&r.4).collect::<Vec<_>>())),
        Step::ok("assister-second","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::Int(assist_cursor)],json!(assist_second.iter().map(|r|&r.4).collect::<Vec<_>>())),
        Step::ok("other-second","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::Int(victim_cursor)],json!(victim_second.iter().map(|r|&r.4).collect::<Vec<_>>())),
        Step::ok("exclusive-empty","charMgr","GetRecentShipKillsAndLosses",vec![Value::Int(2),Value::Int(reports[0].0)],json!([])),
    ];
    let mut capture = Capture::freeze("recent_kills_paging",&steps);
    let (mut client,_peer) = selected(&db,me,corp).await;
    let result = tokio::spawn(async move {
        dao::alliances::set_corporation_alliance(&client.db,corp,None,now).await.unwrap();
        for step in &steps {
            let f = match step.id {"assister-final-only" | "assister-second"=>assister,"other-final-victim" | "other-second"=>other,_=>me};
            client.login.user_id=f.account; client.session.apply(vec![("charid",Value::Int(f.character)),("corpid",Value::Int(if f.character==other.character {enemy}else{corp}))]);
            capture.call(&mut client,step).await;
        }
        capture.finish();
    }).await;
    let kills: Vec<_> = reports.iter().map(|r|r.0).collect();
    db.transaction(|tx,_: &mut ()| { let kills=kills.clone(); Box::pin(async move {
        for id in &kills { dao::jobs::cancel(tx,&format!("{}:{id}",crate::services::bounty::payout::KIND)).await?; }
        tx.execute("DELETE FROM game.bounty_payouts WHERE killmail_id=ANY($1)",&[&kills]).await?;
        tx.execute("DELETE FROM game.killmail_wars WHERE kill_id=ANY($1)",&[&kills]).await?;
        tx.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id=ANY($2)",&[&(dao::map_telemetry::EventSource::Killmail as i16),&kills]).await?;
        tx.execute("DELETE FROM game.killmails WHERE kill_id=ANY($1)",&[&kills]).await?;
        tx.execute("DELETE FROM game.wars WHERE war_id=$1",&[&war.war_id]).await?;
        tx.execute("DELETE FROM game.notifications WHERE receiver_id=ANY($1)",&[&&[me.character,other.character,assister.character][..]]).await?;
        Ok::<(), infinity_storage::Error>(())
    }) },|(),()|async {Ok(())}).await.unwrap();
    remove_alliance(&db,corp,ally).await;
    fixture::cleanup_corporation(&db,corp,&[me.character,assister.character],0).await.unwrap();
    fixture::cleanup_corporation(&db,enemy,&[other.character],0).await.unwrap();
    for f in [me,other,assister] { fixture::cleanup(&db,f).await.unwrap(); }
    result.unwrap();
}
