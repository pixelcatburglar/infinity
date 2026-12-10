//! Maintenance closure against normally deployed Hubs and real claim settlement.
//! The shared typed claim fixture supplies the completed Entosis observation;
//! this scenario checks departure, not the independent warmup/scoring algorithm.
use super::{fixture::Fixture, scenarios};
use {infinity_storage::dao::{alliances, bills, sovereignty::{policy, structures, systems}}, crate::services::{alliances::billing, sovereignty::{deploy::{self, DeployRequest}, lifecycle}}};
use infinity_core::{consts::{ACCOUNT_CASH, BILL_TYPE_ALLIANCE_MAINTENANCE, BILL_STATUS_EXPIRED}, time::filetime_now};

pub(super) async fn run(f: &Fixture) {
    let r = &f.resources;
    let ids = f.ids;
    let first = deploy::deploy(r.clone(), f.identity(0), DeployRequest { source_item_id: ids.sources[0], quantity: 1, whose_behalf: None }).await.unwrap().item_id;
    let second = deploy::deploy(r.clone(), f.identity(1), DeployRequest { source_item_id: ids.sources[1], quantity: 1, whose_behalf: None }).await.unwrap().item_id;
    scenarios::claim_for(f, first, 0).await;
    scenarios::claim_for(f, second, 1).await;
    assert_eq!(systems::for_alliance(&r.db, ids.alliances[0]).await.unwrap().len(), 2);
    assert!(policy::read(&r.db, ids.alliances[0]).await.unwrap().unwrap().current_capital_system.is_some());
    lifecycle::destruct(r.clone(), f.identity(0), first, true).await.unwrap();
    let job = crate::services::sovereignty::jobs::destruct_id(first);
    assert!(infinity_storage::dao::jobs::lock_job(&r.db, &job).await.unwrap().is_some());
    r.db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,20000000)", &[&ids.corps[0], &ACCOUNT_CASH]).await.unwrap();
    bills::set_setting(&r.db, ids.alliances[0], BILL_TYPE_ALLIANCE_MAINTENANCE, true).await.unwrap();
    bills::set_division(&r.db, bills::BillOwner::Alliance(ids.alliances[0]), ACCOUNT_CASH).await.unwrap();
    billing::scan_at(&r.db, &r.world, filetime_now()).await.unwrap();
    let bill = bills::alliance::latest(&r.db, ids.alliances[0]).await.unwrap().unwrap();
    assert_eq!(bill.amount.decimal(), "4000000.00");
    crate::services::bills::maintenance::run_at(&r.db, &r.world, bill.due).await.unwrap();
    assert_eq!(bills::get(&r.db, bill.bill_id).await.unwrap().unwrap().status, BILL_STATUS_EXPIRED);
    assert!(alliances::members(&r.db, ids.alliances[0]).await.unwrap().is_empty());
    assert!(alliances::alliance(&r.db, ids.alliances[0]).await.unwrap().unwrap().deleted);
    assert!(systems::for_alliance(&r.db, ids.alliances[0]).await.unwrap().is_empty());
    assert!(policy::read(&r.db, ids.alliances[0]).await.unwrap().is_none());
    tokio::time::timeout(std::time::Duration::from_secs(5),
        crate::services::sovereignty::windows::freeze(r, ids.alliances[0], filetime_now()))
        .await.expect("retired alliance window job must finish").unwrap();
    assert!(policy::read(&r.db, ids.alliances[0]).await.unwrap().is_none());
    assert!(infinity_storage::dao::jobs::lock_job(&r.db, &crate::services::sovereignty::windows::id(ids.alliances[0])).await.unwrap().is_none());
    assert!(infinity_storage::dao::jobs::lock_job(&r.db, &job).await.unwrap().is_none());
    for (hub, system) in [(first, ids.systems[0]), (second, ids.systems[1])] {
        let rows = structures::snapshots(&r.db, Some(system), None).await.unwrap();
        let row = rows.iter().find(|row| row.structure.item_id == hub).unwrap();
        assert_eq!(row.owner_id, r.sde.sovereignty.hub().deploy.default_owner);
        assert_eq!(row.system.alliance_id, None);
        assert_eq!(row.system.claim_corporation_id, None);
        assert_eq!(row.structure.self_destruct_due_at, None);
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                assert!(r.world.after(system, 0).await);
                if r.world.with(system, move |state| state.ball(hub).map(|ball| ball.owner_id)).await.flatten() == Some(r.sde.sovereignty.hub().deploy.default_owner) { break; }
            }
        }).await.expect("committed maintenance neutralization did not reach the live actor");
    }
    let balance: String = r.db.query_one("SELECT balance::text AS balance FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&ids.corps[0], &ACCOUNT_CASH]).await.unwrap().get("balance");
    assert_eq!(balance, "20000000.00", "expired maintenance must not auto-pay before catchup");
    crate::services::bills::maintenance::run_at(&r.db, &r.world, bill.due).await.unwrap();
    assert_eq!(bills::alliance::latest(&r.db, ids.alliances[0]).await.unwrap().unwrap().bill_id, bill.bill_id);
}
