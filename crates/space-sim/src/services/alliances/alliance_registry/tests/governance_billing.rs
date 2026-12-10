//! Real registry governance and maintenance scenarios, sharing admission fixtures.
use super::*;
use super::protocol::{alliance_rpc, corp_rpc};
use infinity_core::consts::{ACCOUNT_CASH, BILL_STATUS_PAID, BILL_STATUS_UNPAID, FILETIME_DAY};
use infinity_storage::dao::bills::alliance as periods;

fn identity(s: &mut Scenario, member: bool, corporation: i64, alliance: Option<i64>) {
    let character = if member { s.member } else { s.f.owner };
    s.f.client.session.apply(vec![("charid", Value::Int(character)), ("corpid", Value::Int(corporation)), ("allianceid", alliance.map(Value::Int).unwrap_or(Value::None))]);
}

async fn found(s: &mut Scenario, initial_balance: i64) -> Result<(i64, i64)> {
    let corp = s.corp(s.f.owner).await?;
    s.pilot(s.f.owner, corp, ROLE_DIRECTOR).await?;
    s.f.db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,$3::bigint::numeric)", &[&corp,&ACCOUNT_CASH,&initial_balance]).await?;
    identity(s, false, corp, None);
    let args = vec![Value::unicode(format!("Governance Alliance {corp}")), Value::unicode(format!("G{:04X}", corp % 65536)), Value::unicode("profile"), Value::unicode("https://example.invalid")];
    let alliance = corp_rpc(s, corp, "CreateAlliance", &args).await.map_err(|error| anyhow!("found: {error:?}"))?.as_int().ok_or_else(|| anyhow!("alliance ID"))?;
    s.alliances.push(alliance);
    identity(s, false, corp, Some(alliance));
    Ok((corp, alliance))
}

async fn join(s: &mut Scenario, alliance: i64, executor: i64) -> Result<i64> {
    let corp = s.corp(s.member).await?;
    s.pilot(s.member, corp, ROLE_DIRECTOR).await?;
    identity(s, true, corp, None);
    ensure!(corp_rpc(s, corp, "ApplyToJoinAlliance", &[Value::Int(alliance), Value::unicode("application")]).await.is_ok());
    identity(s, false, executor, Some(alliance));
    ensure!(alliance_rpc(s, alliance, "UpdateApplication", &[Value::Int(corp), Value::unicode("accepted"), Value::Int(i64::from(APP_ACCEPTED))]).await.is_ok());
    Ok(corp)
}

async fn balance(s: &Scenario, corp: i64) -> Result<String> {
    Ok(s.f.db.query_one("SELECT balance::text AS balance FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&corp,&ACCOUNT_CASH]).await?.get("balance"))
}

async fn public_rpc(s: &mut Scenario, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::None;
    let call = Call { request: None, service: "allianceRegistry", method, args, kwargs: &kwargs, bound: false, bind_params: None };
    dispatch(&mut s.f.client, &call).await.expect("public alliance RPC routed")
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run exact in its own process"]
async fn support_changes_live_authority_and_exit_reselects_executor() -> Result<()> {
    let mut s = Scenario::new().await?;
    let result = catch_scenario(async {
        let (executor, alliance) = found(&mut s, 1_010_000_000).await?;
        let member = join(&mut s, alliance, executor).await?;
        ensure!(public_rpc(&mut s, "GetDaysInAlliance", &[Value::Int(alliance), Value::Int(member)]).await.is_ok_and(|value| value == Value::Int(0)));
        let older = public_rpc(&mut s, "GetAllianceMembersOlderThan", &[Value::Int(alliance), Value::Int(0)]).await.map_err(|error| anyhow!("member age: {error:?}"))?;
        ensure!(older == Value::list([Value::Int(executor), Value::Int(member)]));
        ensure!(public_rpc(&mut s, "GetDaysInAlliance", &[Value::Int(member)]).await.is_err(), "wrong age argument shape accepted");
        identity(&mut s, true, member, Some(alliance));
        ensure!(alliance_rpc(&mut s, alliance, "DeclareExecutorSupport", &[Value::Int(member)]).await.is_ok());
        ensure!(dao::executor_corp(&s.f.db, alliance).await? == Some(executor), "half is not a majority");
        identity(&mut s, false, executor, Some(alliance));
        ensure!(alliance_rpc(&mut s, alliance, "DeclareExecutorSupport", &[Value::Int(member)]).await.is_ok());
        ensure!(dao::executor_corp(&s.f.db, alliance).await? == Some(member));
        ensure!(alliance_rpc(&mut s, alliance, "UpdateAlliance", &[Value::unicode("forbidden"), Value::unicode("")]).await.is_err(), "old executor retained write authority");
        let bill = periods::latest(&s.f.db, alliance).await?.unwrap();
        ensure!(alliance_rpc(&mut s, alliance, "PayBill", &[Value::Int(bill.bill_id), Value::Int(i64::from(ACCOUNT_CASH))]).await.is_err(), "old wallet retained authority");
        identity(&mut s, true, member, Some(alliance));
        ensure!(alliance_rpc(&mut s, alliance, "UpdateAlliance", &[Value::unicode("new executor"), Value::unicode("https://example.invalid")]).await.is_ok());
        ensure!(dao::alliance(&s.f.db, alliance).await?.unwrap().description == "new executor");
        ensure!(alliance_rpc(&mut s, alliance, "SetRelationship", &[Value::Int(5), Value::Int(executor)]).await.is_ok());
        ensure!(dao::relationship(&s.f.db, alliance, executor).await? == Some(5));
        ensure!(alliance_rpc(&mut s, alliance, "DeleteRelationship", &[Value::Int(executor)]).await.is_ok());
        ensure!(dao::relationship(&s.f.db, alliance, executor).await?.is_none());
        ensure!(drain(&mut s.existing).iter().any(|(event, _)| event == "OnAllianceRelationshipChanged"));
        s.f.db.execute("UPDATE game.alliances SET dictatorial=true WHERE alliance_id=$1", &[&alliance]).await?;
        ensure!(alliance_rpc(&mut s, alliance, "DeclareExecutorSupport", &[Value::Int(executor)]).await.is_err(), "dictatorial support escaped incumbent");
        ensure!(alliance_rpc(&mut s, alliance, "DeleteMember", &[Value::Int(member)]).await.is_ok());
        ensure!(dao::executor_corp(&s.f.db, alliance).await? == Some(executor), "remaining continuous member not selected");
        ensure!(state(&s, member).await?.0.is_none());
        Ok(())
    }).await;
    s.cleanup().await;
    result.unwrap()
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run exact in its own process"]
async fn period_payment_is_exact_once_and_insufficient_balance_is_unchanged() -> Result<()> {
    let mut s = Scenario::new().await?;
    let result = catch_scenario(async {
        let (executor, alliance) = found(&mut s, 1_001_000_000).await?;
        let first = periods::latest(&s.f.db, alliance).await?.unwrap();
        ensure!(first.amount.decimal() == "2000000.00" && first.due == first.period_start.unwrap() + 30 * FILETIME_DAY);
        ensure!(balance(&s, executor).await? == "1000000.00");
        let args = [Value::Int(first.bill_id), Value::Int(i64::from(ACCOUNT_CASH))];
        ensure!(alliance_rpc(&mut s, alliance, "PayBill", &args).await.is_err());
        ensure!(balance(&s, executor).await? == "1000000.00" && periods::latest(&s.f.db, alliance).await?.unwrap().status == BILL_STATUS_UNPAID);
        s.f.db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
            infinity_economy::wallets::corp_credit(tx, outbox, executor, ACCOUNT_CASH, infinity_core::isk::IskAmount::from_whole_isk(2_000_000).unwrap()).await
        }), |value, _: Outbox| async move { Ok::<_, CallError>(value) }).await.map_err(|error| anyhow!("fund: {error:?}"))?;
        ensure!(alliance_rpc(&mut s, alliance, "PayBill", &args).await.is_ok());
        ensure!(alliance_rpc(&mut s, alliance, "PayBill", &args).await.is_err());
        ensure!(balance(&s, executor).await? == "1000000.00" && periods::latest(&s.f.db, alliance).await?.unwrap().status == BILL_STATUS_PAID);
        ensure!(alliance_rpc(&mut s, alliance, "GetBillBalance", &[Value::Int(first.bill_id)]).await.is_ok_and(|value| value == Value::Float(0.0)));
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, first.due).await.map_err(|error| anyhow!("scan: {error:?}"))?;
        let second = periods::latest(&s.f.db, alliance).await?.unwrap();
        ensure!(second.bill_id != first.bill_id && second.period_start == first.period_end);
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, first.due).await.map_err(|error| anyhow!("replay: {error:?}"))?;
        ensure!(periods::latest(&s.f.db, alliance).await?.unwrap().bill_id == second.bill_id);
        let legacy_corp = s.corp(s.member).await?;
        s.pilot(s.member, legacy_corp, ROLE_DIRECTOR).await?;
        let legacy = s.alliance(legacy_corp).await?;
        s.f.db.execute("UPDATE game.corporations SET alliance_id=$2,alliance_joined=1 WHERE corporation_id=$1", &[&legacy_corp,&legacy]).await?;
        // Ambiguous old employment rows are a valid upgrade fixture, not a new
        // event stream. The current durable member row defines the cutover.
        s.f.db.execute("INSERT INTO game.alliance_history(corporation_id,alliance_id,start_date) VALUES($1,$2,1),($1,NULL,1)", &[&legacy_corp,&legacy]).await?;
        let old_debt: i64 = s.f.db.query_one("INSERT INTO game.bills(bill_type,debtor_id,creditor_id,amount,due,created) VALUES(1,$1,$2,17,1,1) RETURNING bill_id", &[&legacy,&infinity_core::consts::OWNER_SCC]).await?.get("bill_id");
        let cutover = infinity_core::time::filetime_now();
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, cutover).await.map_err(|error| anyhow!("upgrade scan: {error:?}"))?;
        let first_legacy = periods::latest(&s.f.db, legacy).await?.unwrap();
        ensure!(first_legacy.period_start.unwrap() >= cutover && first_legacy.due == first_legacy.period_start.unwrap() + 30 * FILETIME_DAY);
        ensure!(first_legacy.amount.decimal() == "2000000.00" && !dao::alliance(&s.f.db, legacy).await?.unwrap().deleted);
        let baseline = dao::billing::read(&s.f.db, legacy).await?.unwrap();
        ensure!(baseline.members == vec![legacy_corp] && baseline.at == first_legacy.period_start.unwrap());
        let old = infinity_storage::dao::bills::get(&s.f.db, old_debt).await?.unwrap();
        ensure!(old.status == BILL_STATUS_UNPAID && old.amount.decimal() == "17.00", "upgrade changed a preexisting debt");
        Ok(())
    }).await;
    s.cleanup().await;
    result.unwrap()?;
    Box::pin(delayed_membership_snapshot(true)).await?;
    Box::pin(delayed_membership_snapshot(false)).await
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run exact in its own process"]
async fn overdue_catchup_closes_every_member_without_automatic_resurrection() -> Result<()> {
    let mut s = Scenario::new().await?;
    let result = catch_scenario(async {
        let (executor, alliance) = found(&mut s, 1_020_000_000).await?;
        let member = join(&mut s, alliance, executor).await?;
        let first = periods::latest(&s.f.db, alliance).await?.unwrap();
        ensure!(first.amount.decimal() == "2000000.00", "joining must not rebill the current snapshot");
        infinity_storage::dao::bills::set_setting(&s.f.db, alliance, infinity_core::consts::BILL_TYPE_ALLIANCE_MAINTENANCE, true).await?;
        let before = balance(&s, executor).await?;
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, first.due + FILETIME_DAY).await.map_err(|error| anyhow!("catchup: {error:?}"))?;
        ensure!(dao::members(&s.f.db, alliance).await?.is_empty());
        ensure!(dao::alliance(&s.f.db, alliance).await?.unwrap().deleted && dao::executor_corp(&s.f.db, alliance).await?.is_none());
        ensure!(state(&s, executor).await?.0.is_none() && state(&s, member).await?.0.is_none());
        ensure!(dao::employment(&s.f.db, member).await?.first().is_some_and(|entry| entry.alliance.is_none()));
        ensure!(balance(&s, executor).await? == before, "catchup auto-paid expired debt");
        ensure!(infinity_storage::dao::sovereignty::systems::for_alliance(&s.f.db, alliance).await?.is_empty());
        ensure!(infinity_storage::dao::sovereignty::policy::read(&s.f.db, alliance).await?.is_none());
        let histories = state(&s, executor).await?.3;
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, first.due + 2 * FILETIME_DAY).await.map_err(|error| anyhow!("restart replay: {error:?}"))?;
        ensure!(state(&s, executor).await?.3 == histories && balance(&s, executor).await? == before);
        ensure!(drain(&mut s.joining).iter().any(|(event, args)| event == "__session" && args.contains(&Value::tuple([Value::str("allianceid"), Value::None]))));
        Ok(())
    }).await;
    s.cleanup().await;
    result.unwrap()
}

/// A short positive typed duration exercises real RPC event times. Production
/// content remains thirty days; no saved date, event or invoice is rewritten.
async fn delayed_membership_snapshot(late_join: bool) -> Result<()> {
    let mut s = Scenario::new().await?;
    let result = catch_scenario(async {
        let executor = s.corp(s.f.owner).await?;
        s.pilot(s.f.owner, executor, ROLE_DIRECTOR).await?;
        let alliance = s.alliance(executor).await?;
        s.f.db.execute("UPDATE game.corporations SET alliance_id=$2,alliance_joined=1 WHERE corporation_id=$1", &[&executor,&alliance]).await?;
        s.f.db.execute("INSERT INTO game.corp_wallets(corporation_id,account_key,balance) VALUES($1,$2,20000000)", &[&executor,&ACCOUNT_CASH]).await?;
        identity(&mut s, false, executor, Some(alliance));
        let leaving = if late_join { None } else { Some(join(&mut s, alliance, executor).await?) };
        let pin = crate::services::alliances::policy::prepare().map_err(|error| anyhow!("{error:?}"))?;
        let rules = infinity_social::alliances::policy::Policy {
            period_ticks: infinity_core::time::filetime_ticks_from_seconds(15),
            ..*crate::services::alliances::policy::rules(&pin).map_err(|error| anyhow!("{error:?}"))?
        };
        {
            let _market = infinity_economy::market::lock().await;
            let world = &*s.f.world;
            s.f.db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
                infinity_storage::dao::corporations::registry::lock_admission(tx, &[alliance], &[executor], &[]).await.map_err(db_err)?;
                let start = infinity_core::time::filetime_now();
                infinity_social::alliances::billing::issue(tx, outbox, alliance, start, &rules, start).await
            }), |value, outbox| async move { dispatch_world(value, outbox, world) }).await.map_err(|error| anyhow!("short initial period: {error:?}"))?;
        }
        let first = periods::latest(&s.f.db, alliance).await?.unwrap();
        let before = dao::billing::read(&s.f.db, alliance).await?.unwrap();
        let expected = if late_join { "2000000.00" } else { "4000000.00" };
        ensure!(first.amount.decimal() == expected);
        ensure!(alliance_rpc(&mut s, alliance, "PayBill", &[Value::Int(first.bill_id), Value::Int(i64::from(ACCOUNT_CASH))]).await.is_ok());
        let wait_ms = infinity_core::time::ms_from_filetime_ticks(first.due.saturating_sub(infinity_core::time::filetime_now())).max(0);
        tokio::time::sleep(Duration::from_millis(u64::try_from(wait_ms)? + 1)).await;
        if late_join {
            join(&mut s, alliance, executor).await?;
        } else {
            identity(&mut s, true, leaving.unwrap(), Some(alliance));
            ensure!(alliance_rpc(&mut s, alliance, "DeleteMember", &[Value::Int(leaving.unwrap())]).await.is_ok());
        }
        let current = dao::members(&s.f.db, alliance).await?.len();
        ensure!(current == if late_join { 2 } else { 1 });
        let scan = infinity_core::time::filetime_now();
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, scan).await.map_err(|error| anyhow!("delayed scan: {error:?}"))?;
        let second = periods::latest(&s.f.db, alliance).await?.unwrap();
        ensure!(second.period_start == first.period_end && second.amount.decimal() == expected, "late membership changed period-start snapshot");
        ensure!(balance(&s, executor).await? == if late_join { "18000000.00" } else { "16000000.00" }, "departure refunded or joining charged outside its period");
        crate::services::alliances::billing::scan_at(&s.f.db, &s.f.world, scan).await.map_err(|error| anyhow!("delayed replay: {error:?}"))?;
        ensure!(periods::latest(&s.f.db, alliance).await?.unwrap().bill_id == second.bill_id);
        let after = dao::billing::read(&s.f.db, alliance).await?.unwrap();
        ensure!(after.at == before.at && after.members == before.members && after.event_floor == before.event_floor, "billing baseline rolled forward");
        Ok(())
    }).await;
    s.cleanup().await;
    result.unwrap()
}
