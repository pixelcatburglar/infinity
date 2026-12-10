//! Organization bulletin/contact/label player flows through registry dispatch.
use crate::{client::Client, db::Db, services::tests::{self, fixture}};
use infinity_service::call::{Call, CallResult};
use infinity_core::consts::ROLE_DIRECTOR;
use infinity_storage::dao::orgs;
use marshal::Value;
use serde_json::json;

async fn rpc(client: &mut Client, owner: i64, alliance: bool, method: &str, args: &[Value], kwargs: Value) -> CallResult {
    let binding = if alliance { Value::tuple([Value::Int(owner), Value::Bool(false)]) } else { Value::Int(owner) };
    crate::services::dispatch(client, &Call { request: None, service: if alliance { "allianceRegistry" } else { "corpRegistry" }, method, args, kwargs: &kwargs, bound: true, bind_params: Some(&binding) }).await
}
async fn cleanup(db: &Db, owner: i64) {
    for row in orgs::bulletins(db, owner).await.unwrap() { orgs::delete_bulletin(db, row.id, owner).await.unwrap(); }
    let ids: Vec<_> = orgs::contacts(db, owner).await.unwrap().into_iter().map(|r| r.id).collect();
    orgs::delete_contacts(db, owner, &ids).await.unwrap();
    for row in orgs::labels(db, owner).await.unwrap() { orgs::delete_label(db, row.id, owner).await.unwrap(); }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn bulletins_reject_stale_edits_and_old_membership() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let (corp, other, alliance) = crate::dao::mailing_lists::tests::organizations(&db, owner.character).await.unwrap();
    fixture::assign_corporation(&db, owner.character, corp, ROLE_DIRECTOR).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut client, _peer) = tests::client(test_db.clone(), owner.character).await;
        client.session.apply(vec![("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance))]);
        assert_eq!(rpc(&mut client, corp, false, "CharGetAllyBaseCost", &[], Value::None).await.unwrap(), Value::Int(0));
        for method in ["DeclareWarAgainst", "SetStructureReinforceDefault", "RegisterNewAcceptStructureSettings"] {
            assert!(rpc(&mut client, corp, false, method, &[], Value::None).await.is_err());
        }
        for (organization, is_alliance, capture) in [(corp, false, "corp-bulletins"), (alliance, true, "alliance-bulletins")] {
            rpc(&mut client, organization, is_alliance, "AddBulletin", &[Value::unicode("\u{516c}\u{544a}"), Value::unicode("\u{6b63}\u{6587}")], Value::None).await.unwrap();
            let rows = orgs::bulletins(&test_db, organization).await.unwrap();
            let row = &rows[0];
            let seen = Value::dict([("bulletinID", Value::Int(row.id)), ("editDateTime", Value::Int(row.edit_date))]);
            rpc(&mut client, organization, is_alliance, "AddBulletin", &[Value::unicode("\u{4fee}\u{8ba2}"), Value::unicode("\u{65b0}\u{6b63}\u{6587}")], seen.clone()).await.unwrap();
            assert!(rpc(&mut client, organization, is_alliance, "AddBulletin", &[Value::unicode("\u{8fc7}\u{671f}"), Value::unicode("\u{4e0d}\u{80fd}\u{8986}\u{76d6}")], seen).await.is_err());
            rpc(&mut client, organization, is_alliance, "UpdateBulletinOrder", &[Value::list([Value::Int(row.id)])], Value::None).await.unwrap();
            let value = rpc(&mut client, organization, is_alliance, "GetBulletins", &[], Value::None).await.unwrap();
            assert_eq!(marshal::loads(&marshal::dumps(&value)).unwrap(), value);
            tests::organization_capture::record("org-bulletins", capture, &value,
                json!({"charid":owner.character,"corpid":corp,"allianceid":alliance}), json!({"rows":[{"bulletinID":row.id,"ownerID":organization,"title":"\u{4fee}\u{8ba2}","sortOrder":0}]}), None);
            assert_eq!(orgs::bulletins(&test_db, organization).await.unwrap()[0].title, "\u{4fee}\u{8ba2}");
        }
        fixture::assign_corporation(&test_db, owner.character, other, 0).await.unwrap();
        for (organization, is_alliance) in [(corp, false), (alliance, true)] {
            assert!(rpc(&mut client, organization, is_alliance, "GetBulletins", &[], Value::None).await.is_err());
        }
    }).await;
    for organization in [corp, alliance] { cleanup(&db, organization).await; }
    fixture::assign_corporation(&db, owner.character, 1, 0).await.unwrap();
    crate::dao::mailing_lists::tests::delete_organizations(&db, corp, other, alliance).await.unwrap();
    fixture::cleanup(&db, owner).await.unwrap();
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn contact_labels_serialize_and_notify_current_members() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let guest = fixture::create(&db).await.unwrap();
    let (corp, other, alliance) = crate::dao::mailing_lists::tests::organizations(&db, owner.character).await.unwrap();
    fixture::assign_corporation(&db, owner.character, corp, ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db, guest.character, corp, 0).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut client, _peer) = tests::client(test_db.clone(), owner.character).await;
        client.session.apply(vec![("corpid", Value::Int(corp)), ("allianceid", Value::Int(alliance))]);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        client.world.register_pilot(guest.character, tx);
        for (organization, is_alliance, contacts_id, labels_id) in [(corp, false, "corp-contacts", "corp-labels"), (alliance, true, "alliance-contacts", "alliance-labels")] {
            let add = if is_alliance { "AddAllianceContact" } else { "AddCorporateContact" };
            rpc(&mut client, organization, is_alliance, add, &[Value::Int(other), Value::Float(5.0)], Value::None).await.unwrap();
            let kind = if is_alliance { infinity_social::orgs::Owner::Alliance(organization) } else { infinity_social::orgs::Owner::Corporation(organization) };
            let create = |name: &str| infinity_social::orgs::execute(&test_db, owner.character, kind,
                infinity_social::orgs::Request::CreateLabel(name.into(), Some(1)), |value, outbox: crate::db::outbox::Outbox| crate::db::outbox::dispatch_world(value, outbox, &client.world));
            let (first, second) = tokio::join!(create("\u{53cb}\u{519b}"), create("\u{540e}\u{52e4}"));
            let (first, second) = (first.unwrap().as_int().unwrap(), second.unwrap().as_int().unwrap());
            assert_ne!(first, second);
            rpc(&mut client, organization, is_alliance, "AssignLabels", &[Value::list([Value::Int(other)]), Value::Int(first | second)], Value::None).await.unwrap();
            rpc(&mut client, organization, is_alliance, "DeleteLabel", &[Value::Int(first)], Value::None).await.unwrap();
            let row = &orgs::contacts(&test_db, organization).await.unwrap()[0];
            assert_eq!(row.label_mask, second);
            let method = if is_alliance { "GetAllianceContacts" } else { "GetCorporateContacts" };
            let value = rpc(&mut client, organization, is_alliance, method, &[], Value::None).await.unwrap();
            tests::organization_capture::record("org-contact-labels", contacts_id, &value, json!({"charid":owner.character,"corpid":corp,"allianceid":alliance}), json!({"rows":[{"contactID":other,"relationshipID":5.0,"labelMask":second}]}), None);
            let labels = rpc(&mut client, organization, is_alliance, "GetLabels", &[], Value::None).await.unwrap();
            tests::organization_capture::record("org-contact-labels", labels_id, &labels, json!({"charid":owner.character,"corpid":corp,"allianceid":alliance}), json!({"rows":[{"labelID":second,"name":"\u{540e}\u{52e4}","color":1}]}), None);
            let events: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
            let (event, args) = events.iter().rev().find(|(event, _)| event == "OnOrganizationContactsUpdated").unwrap();
            assert_eq!(args[0], Value::Int(organization));
            tests::organization_capture::record(if is_alliance { "alliance-contact-labels" } else { "corp-contact-labels" }, if is_alliance { "alliance-contact-update" } else { "contact-update" }, &Value::tuple(args.clone()), json!({"charid":guest.character,"corpid":corp,"allianceid":alliance}), json!({"contact":{"contactID":other,"relationshipID":5.0,"labelMask":second}}), Some((event, guest.character)));
            assert!(!events.iter().any(|(event, _)| event == "OnMyLabelsChanged"));
        }
    }).await;
    for organization in [corp, alliance] { cleanup(&db, organization).await; }
    for f in [owner, guest] { fixture::assign_corporation(&db, f.character, 1, 0).await.unwrap(); }
    crate::dao::mailing_lists::tests::delete_organizations(&db, corp, other, alliance).await.unwrap();
    for f in [owner, guest] { fixture::cleanup(&db, f).await.unwrap(); }
    result.unwrap();
}
