//! Industry persistence for blueprints, jobs and materials.
//! The owning services support `eve/client/script/industry`; this DAO has no wire contract.
//! Uses `game.items`, `game.blueprints` and `game.industry_jobs`.
//! Custody and payer fields are persisted; policy, transactions and notifications remain with callers.
//! Installed jobs transition to ready only when due; cancellation is installed-only.

pub mod map;

use std::collections::HashMap;
use infinity_core::consts::{BLUEPRINT_COPY_QUANTITY, BLUEPRINT_INFINITE_RUNS, INDUSTRY_JOB_STATUS_INSTALLED, INDUSTRY_JOB_STATUS_READY, MAX_STACK_QUANTITY};
use crate::Executor;
use tokio_postgres::Row;

const BLUEPRINT_SQL: &str = "SELECT i.item_id, i.type_id, i.owner_id, i.location_id, i.flag_id, COALESCE(loc.location_id, i.location_id)::bigint AS station_id, i.singleton, i.quantity,
                    COALESCE(b.material_efficiency, 0) AS material_efficiency, COALESCE(b.time_efficiency, 0) AS time_efficiency, COALESCE(b.runs, $2) AS runs
             FROM game.items i
             LEFT JOIN game.items loc ON loc.item_id = i.location_id
             LEFT JOIN game.blueprints b ON b.item_id = i.item_id
             WHERE i.item_id = $1";
const SET_BLUEPRINT_SQL: &str = "INSERT INTO game.blueprints (item_id, material_efficiency, time_efficiency, runs) VALUES ($1, $2, $3, $4)
             ON CONFLICT (item_id) DO UPDATE SET material_efficiency = $2, time_efficiency = $3, runs = $4";
const JOB_SELECT: &str = "SELECT job_id, installer_id, owner_id, activity_id, blueprint_id, blueprint_type_id, blueprint_copy, facility_id,
        solar_system_id, runs, licensed_runs, successful_runs, product_type_id, optional_type_id, cost, probability, time_seconds,
        start_date, end_date, completed_date, completed_by, status, input_location_id, input_flag_id, output_location_id, output_flag_id,
        wallet_owner_id, wallet_account_key, blueprint_location_id, blueprint_flag_id, soul_bound_owner_id
    FROM game.industry_jobs";
const COUNTS_SQL: &str = "SELECT activity_id, count(*) AS count FROM game.industry_jobs WHERE installer_id = $1 AND status = $2 GROUP BY 1";
const AVAILABLE_SQL: &str = "SELECT type_id, LEAST(sum(quantity), $4::bigint)::bigint AS quantity FROM game.items
             WHERE owner_id = $1 AND location_id = $2 AND flag_id = $3 AND NOT singleton
             AND NOT EXISTS (SELECT 1 FROM game.item_soul_bindings b WHERE b.item_id = game.items.item_id AND ($5::bigint IS NULL OR b.bound_owner_id <> $5)) GROUP BY type_id";
const BUSY_SQL: &str = "SELECT EXISTS (SELECT 1 FROM game.industry_jobs WHERE blueprint_id = ANY($1) AND status = ANY($2)) AS exists";
const INSERT_JOB_SQL: &str = "INSERT INTO game.industry_jobs (installer_id, owner_id, activity_id, blueprint_id, blueprint_type_id, blueprint_copy, facility_id,
                                                         solar_system_id, runs, licensed_runs, product_type_id, optional_type_id, cost, probability,
                                                         time_seconds, start_date, end_date, status, input_location_id, input_flag_id, output_location_id, output_flag_id,
                                                         wallet_owner_id, wallet_account_key, blueprint_location_id, blueprint_flag_id, soul_bound_owner_id)
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27) RETURNING job_id";
const DELETE_BLUEPRINT_SQL: &str = "DELETE FROM game.blueprints WHERE item_id = ANY($1)";
const INSERT_COPY_SQL: &str = "INSERT INTO game.items (type_id, owner_id, location_id, flag_id, quantity, singleton) VALUES ($1, $2, $3, $4, $5, true) RETURNING item_id";
const DELIVER_SQL: &str = "UPDATE game.industry_jobs SET status = $2, successful_runs = $3, completed_date = $4, completed_by = $5 WHERE job_id = $1 AND status = $6";
const CANCEL_SQL: &str = "UPDATE game.industry_jobs SET status = $2, completed_date = $3, completed_by = $4 WHERE job_id = $1 AND status = $5";

pub struct Blueprint {
    pub item_id: i64, pub type_id: i32, pub owner: i64, pub station: Option<i64>,
    pub location: i64, pub flag: i32,
    pub singleton: bool, pub copy: bool,
    pub me: i32, pub te: i32, pub runs: i32,
}
impl Blueprint {
    fn from_row(r: &Row) -> Self {
        let singleton = r.get("singleton");
        let quantity: i64 = r.get("quantity");
        Self { item_id: r.get("item_id"), type_id: r.get("type_id"), owner: r.get("owner_id"), station: r.get("station_id"),
            location: r.get("location_id"), flag: r.get("flag_id"),
            singleton, copy: singleton && quantity == BLUEPRINT_COPY_QUANTITY,
            me: r.get("material_efficiency"), te: r.get("time_efficiency"), runs: r.get("runs") }
    }
}
#[derive(Clone)]
pub struct Job {
    pub id: i64, pub installer: i64, pub owner: i64, pub activity: i32,
    pub blueprint_id: i64, pub blueprint_type: i32, pub blueprint_copy: bool,
    pub facility: i64, pub system: i64, pub runs: i32, pub licensed_runs: i32,
    pub successful_runs: Option<i32>, pub product_type: Option<i32>, pub optional_type: Option<i32>,
    pub cost: f64, pub probability: f64, pub time: i64, pub start: i64, pub end: i64,
    pub completed: Option<i64>, pub completed_by: Option<i64>, pub status: i32,
    pub input_location: i64, pub input_flag: i32, pub output_location: i64, pub output_flag: i32,
    pub wallet_owner: i64, pub wallet_account_key: i32, pub blueprint_location: i64, pub blueprint_flag: i32,
    pub soul_bound_owner: Option<i64>,
}
impl Job {
    fn from_row(r: &Row) -> Self {
        Self { id: r.get("job_id"), installer: r.get("installer_id"), owner: r.get("owner_id"), activity: r.get("activity_id"),
            blueprint_id: r.get("blueprint_id"), blueprint_type: r.get("blueprint_type_id"), blueprint_copy: r.get("blueprint_copy"),
            facility: r.get("facility_id"), system: r.get("solar_system_id"), runs: r.get("runs"), licensed_runs: r.get("licensed_runs"),
            successful_runs: r.get("successful_runs"), product_type: r.get("product_type_id"), optional_type: r.get("optional_type_id"),
            cost: r.get("cost"), probability: r.get("probability"), time: r.get("time_seconds"), start: r.get("start_date"),
            end: r.get("end_date"), completed: r.get("completed_date"), completed_by: r.get("completed_by"), status: r.get("status"),
            input_location: r.get("input_location_id"), input_flag: r.get("input_flag_id"),
            output_location: r.get("output_location_id"), output_flag: r.get("output_flag_id"),
            wallet_owner: r.get("wallet_owner_id"), wallet_account_key: r.get("wallet_account_key"),
            blueprint_location: r.get("blueprint_location_id"), blueprint_flag: r.get("blueprint_flag_id"),
            soul_bound_owner: r.get("soul_bound_owner_id") }
    }
}
struct CountRow { activity_id: i32, count: i64 }
impl CountRow { fn from_row(r: &Row) -> Self { Self { activity_id: r.get("activity_id"), count: r.get("count") } } }
struct AvailableRow { type_id: i32, quantity: i64 }
impl AvailableRow { fn from_row(r: &Row) -> Self { Self { type_id: r.get("type_id"), quantity: r.get("quantity") } } }
struct BusyRow { exists: bool }
impl BusyRow { fn from_row(r: &Row) -> Self { Self { exists: r.get("exists") } } }
struct ItemIdRow { item_id: i64 }
impl ItemIdRow { fn from_row(r: &Row) -> Self { Self { item_id: r.get("item_id") } } }
struct JobIdRow { job_id: i64 }
impl JobIdRow { fn from_row(r: &Row) -> Self { Self { job_id: r.get("job_id") } } }
pub struct Deadline { pub id: i64, pub end: i64 }
impl Deadline { fn from_row(r: &Row) -> Self { Self { id: r.get("job_id"), end: r.get("end_date") } } }

pub async fn installed_deadlines(ex: &(impl Executor + ?Sized)) -> Result<Vec<Deadline>, crate::Error> {
    Ok(ex.query("SELECT job_id, end_date FROM game.industry_jobs WHERE status = $1 ORDER BY job_id", &[&INDUSTRY_JOB_STATUS_INSTALLED]).await?.iter().map(Deadline::from_row).collect())
}
pub async fn mark_ready(ex: &(impl Executor + ?Sized), id: i64, now: i64) -> Result<u64, crate::Error> {
    ex.execute("UPDATE game.industry_jobs SET status = $2 WHERE job_id = $1 AND status = $3 AND end_date <= $4", &[&id, &INDUSTRY_JOB_STATUS_READY, &INDUSTRY_JOB_STATUS_INSTALLED, &now]).await
}

pub async fn blueprint(ex: &(impl Executor + ?Sized), item_id: i64) -> Result<Option<Blueprint>, crate::Error> {
    Ok(ex.query_opt(BLUEPRINT_SQL, &[&item_id, &BLUEPRINT_INFINITE_RUNS]).await?.as_ref().map(Blueprint::from_row))
}
pub async fn set_blueprint(ex: &(impl Executor + ?Sized), item_id: i64, me: i32, te: i32, runs: i32) -> Result<(), crate::Error> {
    ex.execute(SET_BLUEPRINT_SQL, &[&item_id, &me, &te, &runs]).await?; Ok(())
}
pub async fn job(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<Job>, crate::Error> {
    Ok(ex.query_opt(&format!("{JOB_SELECT} WHERE job_id = $1"), &[&id]).await?.as_ref().map(Job::from_row))
}
pub async fn jobs_by_owner(ex: &(impl Executor + ?Sized), owner: i64, completed: bool, installed_status: i32, cutoff: i64) -> Result<Vec<Job>, crate::Error> {
    let statuses = [installed_status, INDUSTRY_JOB_STATUS_READY];
    let rows = if completed {
        ex.query(&format!("{JOB_SELECT} WHERE owner_id = $1 AND (status = ANY($2) OR completed_date >= $3) ORDER BY job_id"), &[&owner, &statuses.as_slice(), &cutoff]).await?
    } else {
        ex.query(&format!("{JOB_SELECT} WHERE owner_id = $1 AND status = ANY($2) ORDER BY job_id"), &[&owner, &statuses.as_slice()]).await?
    };
    Ok(rows.iter().map(Job::from_row).collect())
}
pub async fn job_counts(ex: &(impl Executor + ?Sized), installer: i64, installed_status: i32) -> Result<HashMap<i32, i64>, crate::Error> {
    Ok(ex.query(COUNTS_SQL, &[&installer, &installed_status]).await?.iter().map(|r| { let r = CountRow::from_row(r); (r.activity_id, r.count) }).collect())
}
pub async fn available(ex: &(impl Executor + ?Sized), owner: i64, station: i64, flag: i32, allowed_binding_owner: Option<i64>) -> Result<HashMap<i32, i64>, crate::Error> {
    Ok(ex.query(AVAILABLE_SQL, &[&owner, &station, &flag, &MAX_STACK_QUANTITY, &allowed_binding_owner]).await?.iter().map(|r| { let r = AvailableRow::from_row(r); (r.type_id, r.quantity) }).collect())
}
pub async fn has_active_blueprint_job(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<bool, crate::Error> {
    let statuses = [INDUSTRY_JOB_STATUS_INSTALLED, INDUSTRY_JOB_STATUS_READY];
    Ok(BusyRow::from_row(&ex.query_one(BUSY_SQL, &[&ids, &statuses.as_slice()]).await?).exists)
}
pub async fn insert_job(ex: &(impl Executor + ?Sized), job: &Job) -> Result<i64, crate::Error> {
    Ok(JobIdRow::from_row(&ex.query_one(INSERT_JOB_SQL, &[&job.installer, &job.owner, &job.activity, &job.blueprint_id, &job.blueprint_type, &job.blueprint_copy, &job.facility, &job.system, &job.runs, &job.licensed_runs, &job.product_type, &job.optional_type, &job.cost, &job.probability, &job.time, &job.start, &job.end, &job.status, &job.input_location, &job.input_flag, &job.output_location, &job.output_flag, &job.wallet_owner, &job.wallet_account_key, &job.blueprint_location, &job.blueprint_flag, &job.soul_bound_owner]).await?).job_id)
}
pub async fn delete_blueprint_state(ex: &(impl Executor + ?Sized), ids: &[i64]) -> Result<u64, crate::Error> {
    ex.execute(DELETE_BLUEPRINT_SQL, &[&ids]).await
}
pub async fn delete_blueprint_item(ex: &(impl Executor + ?Sized), item_id: i64) -> Result<(), crate::Error> {
    crate::dao::items::inventory::delete(ex, item_id).await?;
    delete_blueprint_state(ex, &[item_id]).await?; Ok(())
}
pub async fn insert_copy(ex: &(impl Executor + ?Sized), type_id: i32, owner: i64, station: i64, flag: i32, quantity: i64) -> Result<i64, crate::Error> {
    Ok(ItemIdRow::from_row(&ex.query_one(INSERT_COPY_SQL, &[&type_id, &owner, &station, &flag, &quantity]).await?).item_id)
}
pub async fn deliver_job(ex: &(impl Executor + ?Sized), job: &Job, expected_status: i32) -> Result<u64, crate::Error> {
    ex.execute(DELIVER_SQL, &[&job.id, &job.status, &job.successful_runs, &job.completed, &job.completed_by, &expected_status]).await
}
pub async fn cancel_job(ex: &(impl Executor + ?Sized), job: &Job, completed_by: i64, installed_status: i32) -> Result<u64, crate::Error> {
    ex.execute(CANCEL_SQL, &[&job.id, &job.status, &job.completed, &completed_by, &installed_status]).await
}
