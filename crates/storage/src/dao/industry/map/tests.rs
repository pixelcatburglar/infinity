//! Isolated SQL-window evidence, not native dispatch evidence. Complete initial
//! job rows are inserted once in a rollback-only transaction; no job clock is edited.
use super::*;
use crate::dao::industry::{insert_job, Job};
use infinity_core::consts::{ACCOUNT_CASH, FILETIME_DAY, FLAG_HANGAR, INDUSTRY_JOB_STATUS_INSTALLED};

#[tokio::test]
#[ignore = "requires an initialized dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn inclusive_window_counts_rows_and_retained_statuses() {
    let url = std::env::var("INFINITY_TEST_DATABASE_URL").expect("dedicated test database URL");
    let (mut client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move { connection.await.unwrap(); });
    let tx = client.transaction().await.unwrap();
    assert_eq!(tx.query_one("SELECT count(*) AS n FROM game.industry_jobs", &[]).await.unwrap().get::<_, i64>("n"), 0, "requires an industry-job-free database; never deletes existing jobs");
    let now = 2 * FILETIME_DAY;
    let cutoff = now - FILETIME_DAY;
    // Client industry.const: delivered=101, cancelled=102. Runs deliberately differ.
    for (system, activity, start, status, runs, owner) in [
        (2, 1, cutoff, INDUSTRY_JOB_STATUS_INSTALLED, 7, 10),
        (1, 1, now, 102, 3, 11),
        (1, 5, cutoff + 1, 101, 2, 12),
        (1, 1, cutoff - 1, 101, 9, 10),
        (2, 1, now + 1, INDUSTRY_JOB_STATUS_INSTALLED, 8, 11),
    ] {
        let terminal = status != INDUSTRY_JOB_STATUS_INSTALLED;
        insert_job(&tx, &Job {
            id: 0, installer: owner, owner, activity, blueprint_id: owner, blueprint_type: 1,
            blueprint_copy: false, facility: system, system, runs, licensed_runs: 1,
            successful_runs: (status == 101).then_some(runs), product_type: None, optional_type: None,
            cost: 0.0, probability: 1.0, time: 1, start, end: start + 1,
            completed: terminal.then_some(start + 1), completed_by: terminal.then_some(owner), status,
            input_location: system, input_flag: FLAG_HANGAR, output_location: system, output_flag: FLAG_HANGAR,
            wallet_owner: owner, wallet_account_key: ACCOUNT_CASH, blueprint_location: system,
            blueprint_flag: FLAG_HANGAR, soul_bound_owner: None,
        }).await.unwrap();
    }
    let pairs = |rows: Vec<Starts>| rows.into_iter().map(|r| (r.solar_system_id, r.no_of_jobs)).collect::<Vec<(i64, i64)>>();
    assert_eq!(pairs(starts(&tx, cutoff, now, None).await.unwrap()), vec![(1, 2), (2, 1)]);
    assert_eq!(pairs(starts(&tx, cutoff, now, Some(1)).await.unwrap()), vec![(1, 1), (2, 1)]);
    assert_eq!(pairs(starts(&tx, cutoff, now, Some(5)).await.unwrap()), vec![(1, 1)]);
    for activity in [0, -1, 999] { assert!(starts(&tx, cutoff, now, Some(activity)).await.unwrap().is_empty()); }
    assert_eq!(pairs(starts(&tx, cutoff + 1, now - 1, None).await.unwrap()), vec![(1, 1)]);
    tx.rollback().await.unwrap();
    drop(client);
    driver.await.unwrap();
}
