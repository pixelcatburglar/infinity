//! Biography and notebook lifecycle through the real root dispatcher.
//! Mirrors bioPanel.py and notepad.py; uses isolated character and owner_notes
//! rows. Rich text and repeated setting chunks remain original wire values;
//! folder interpretation and GUI rendering are deliberately outside this test.
use super::{capture::{Capture,Step},cleanup,selected};
use crate::services::tests::fixture;
use infinity_core::{consts::{FILETIME_SECOND,FILETIME_UNIX_EPOCH,TYPE_CHARACTER}, messages::character_profile as messages};
use infinity_service::{call::notify_error,values::keyval};
use infinity_storage::dao;
use marshal::Value;

fn label(id:i64,text:&str)->Value {keyval([("noteID",Value::Int(id)),("label",Value::unicode(text))])}
fn note(id:i64,title:&str,body:&str)->Value {Value::list([keyval([("noteID",Value::Int(id)),("label",Value::unicode(title)),("note",Value::unicode(body))])])}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn bio_notes_lifecycle() {
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner=fixture::create(&db).await.unwrap();
    let other=fixture::create(&db).await.unwrap();
    let deleted=fixture::create(&db).await.unwrap();
    db.execute("UPDATE game.characters SET deleted=true WHERE character_id=$1",&[&deleted.character]).await.unwrap();
    let (mut c,_peer)=selected(&db,owner).await;
    let (mut foreign,_foreign_peer)=selected(&db,other).await;
    let (mut forged,_forged_peer)=selected(&db,other).await;
    forged.login.user_id=owner.account;
    let (mut gone,_gone_peer)=selected(&db,deleted).await;
    let (mut no_selection,_no_peer)=selected(&db,owner).await;
    no_selection.session.apply(vec![("charid",Value::None)]);
    // Reserve before freezing. The dedicated database lock excludes another
    // producer from advancing this sequence while these three root adds run.
    let reserved:i64=db.query_one("SELECT nextval('game.owner_notes_note_id_seq') AS id",&[]).await.unwrap().get("id");
    let first=reserved+1; let second=first+1; let third=second+1;
    let rich=format!("<b>{}😀</b>","a".repeat(2491));
    assert_eq!(rich.encode_utf16().count(),2500);
    let chunk="x".repeat(6000);
    let info=dao::characters::social::public_info(&db,owner.character,FILETIME_SECOND,FILETIME_UNIX_EPOCH).await.unwrap().unwrap();
    let public=keyval([
        ("characterID",Value::Int(owner.character)),("characterName",Value::unicode(info.name)),
        ("typeID",Value::Int(TYPE_CHARACTER as i64)),("corporationID",Value::Int(1)),("allianceID",Value::None),
        ("raceID",Value::Int(1)),("bloodlineID",Value::Int(1)),("ancestryID",Value::None),("schoolID",Value::None),
        ("gender",Value::Int(1)),("createDateTime",Value::Int(info.created)),("startDateTime",Value::Int(info.created)),
        ("description",Value::unicode(&rich)),("title",Value::unicode("")),("militiaFactionID",Value::None),
    ]);
    let steps=vec![
        (0,Step::ok(&c,"bio-write","charMgr","SetCharacterDescription",vec![Value::unicode(&rich)],Value::None)),
        (0,Step::ok(&c,"bio-read","charMgr","GetCharacterDescription",vec![Value::Int(owner.character)],Value::unicode(&rich))),
        (0,Step::ok(&c,"bio-public","charMgr","GetPublicInfo",vec![Value::Int(owner.character)],public.clone())),
        (0,Step::ok(&c,"bio-public3","charMgr","GetPublicInfo3",vec![Value::Int(owner.character)],Value::list([public]))),
        (0,Step::refuse(&c,"bio-tags-bound","charMgr","SetCharacterDescription",vec![Value::unicode(format!("{rich}x"))],notify_error(messages::BIO_TOO_LONG))),
        (2,Step::refuse(&forged,"bio-account","charMgr","SetCharacterDescription",vec![Value::unicode("forbidden")],notify_error(messages::CHARACTER_NOT_OWNED))),
        (3,Step::refuse(&gone,"bio-deleted","charMgr","SetCharacterDescription",vec![Value::unicode("forbidden")],notify_error(messages::CHARACTER_NOT_OWNED))),
        (4,Step::refuse(&no_selection,"bio-unselected","charMgr","SetCharacterDescription",vec![Value::unicode("forbidden")],notify_error(messages::CHARACTER_NOT_OWNED))),
        (0,Step::ok(&c,"add-note","charMgr","AddOwnerNote",vec![Value::unicode("N:Title"),Value::unicode("body")],Value::Int(first))),
        (0,Step::ok(&c,"add-chunk-one","charMgr","AddOwnerNote",vec![Value::unicode("S:settings"),Value::unicode(&chunk)],Value::Int(second))),
        (0,Step::ok(&c,"add-chunk-two","charMgr","AddOwnerNote",vec![Value::unicode("S:settings"),Value::unicode("tail")],Value::Int(third))),
        (0,Step::ok(&c,"labels-repeated","charMgr","GetOwnerNoteLabels",vec![],Value::list([label(first,"N:Title"),label(second,"S:settings"),label(third,"S:settings")]))),
        (0,Step::ok(&c,"edit-two-args","charMgr","EditOwnerNote",vec![Value::Int(first),Value::unicode("N:Renamed")],Value::None)),
        (0,Step::ok(&c,"read-preserved","charMgr","GetOwnerNote",vec![Value::Int(first)],note(first,"N:Renamed","body"))),
        (0,Step::ok(&c,"edit-clear","charMgr","EditOwnerNote",vec![Value::Int(first),Value::unicode("N:Renamed"),Value::unicode("")],Value::None)),
        (0,Step::ok(&c,"read-cleared","charMgr","GetOwnerNote",vec![Value::Int(first)],note(first,"N:Renamed",""))),
        (1,Step::refuse(&foreign,"foreign-read","charMgr","GetOwnerNote",vec![Value::Int(first)],notify_error(messages::NOTE_NOT_FOUND))),
        (1,Step::refuse(&foreign,"foreign-edit","charMgr","EditOwnerNote",vec![Value::Int(first),Value::unicode("N:stolen")],notify_error(messages::NOTE_NOT_FOUND))),
        (1,Step::ok(&foreign,"foreign-remove","charMgr","RemoveOwnerNote",vec![Value::Int(first)],Value::None)),
        (1,Step::ok(&foreign,"foreign-labels","charMgr","GetOwnerNoteLabels",vec![],Value::list([]))),
        (0,Step::ok(&c,"remove-one-chunk","charMgr","RemoveOwnerNote",vec![Value::Int(second)],Value::None)),
        (0,Step::ok(&c,"remove-idempotent","charMgr","RemoveOwnerNote",vec![Value::Int(second)],Value::None)),
        (0,Step::ok(&c,"labels-single-delete","charMgr","GetOwnerNoteLabels",vec![],Value::list([label(first,"N:Renamed"),label(third,"S:settings")]))),
        (0,Step::ok(&c,"remaining-chunk","charMgr","GetOwnerNote",vec![Value::Int(third)],note(third,"S:settings","tail"))),
        (2,Step::refuse(&forged,"note-account","charMgr","AddOwnerNote",vec![Value::unicode("N:no"),Value::unicode("no")],notify_error(messages::CHARACTER_NOT_OWNED))),
        (3,Step::refuse(&gone,"note-deleted","charMgr","AddOwnerNote",vec![Value::unicode("N:no"),Value::unicode("no")],notify_error(messages::CHARACTER_NOT_OWNED))),
        (4,Step::refuse(&no_selection,"note-unselected","charMgr","AddOwnerNote",vec![Value::unicode("N:no"),Value::unicode("no")],notify_error(messages::CHARACTER_NOT_OWNED))),
        (0,Step::refuse(&c,"chunk-limit","charMgr","AddOwnerNote",vec![Value::unicode("S:settings"),Value::unicode("x".repeat(6001))],notify_error(messages::INVALID_NOTE))),
        (0,Step::ok(&c,"bio-preserved","charMgr","GetCharacterDescription",vec![Value::Int(owner.character)],Value::unicode(&rich))),
        (0,Step::ok(&c,"bio-clear","charMgr","SetCharacterDescription",vec![Value::unicode("")],Value::None)),
        (0,Step::ok(&c,"bio-cleared","charMgr","GetCharacterDescription",vec![Value::Int(owner.character)],Value::unicode(""))),
        (0,Step::refuse(&c,"removed-note-missing","charMgr","GetOwnerNote",vec![Value::Int(second)],notify_error(messages::NOTE_NOT_FOUND))),
    ];
    let mut capture=Capture::freeze("bio_notebook","services::character::profile_tests::bio_notes::bio_notes_lifecycle",&steps.iter().map(|(_,s)|s.clone()).collect::<Vec<_>>());
    let result=crate::tests::catch_scenario(async {
        for (actor,step) in &steps {
            let client=match actor {0=>&mut c,1=>&mut foreign,2=>&mut forged,3=>&mut gone,_=>&mut no_selection};
            capture.call(client,step).await;
        }
        capture.finish();
    }).await;
    cleanup(&db,&[owner,other,deleted]).await;
    if let Err(error)=result {std::panic::resume_unwind(error);}
}
