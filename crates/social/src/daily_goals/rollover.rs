//! Bounded online daily rollover cursor, ordering and durable continuation.
//! Uses game jobs and UTC daily periods; live session enumeration and Lua
//! assignment admission are supplied by the upper scheduler adapter.
use serde::{Deserialize, Serialize};
use infinity_storage::{Executor, jobs::Job, dao::{jobs, daily_goals::periods::{self, Bounds}}};
/// Server design: one durable cursor shared by all online characters.
pub const KIND: &str = "periodic:daily_goals.rollover";
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor { day_start: i64, after_character: Option<i64> }

pub fn cursor(payload: &str, day_start: i64) -> anyhow::Result<Cursor> {
    if payload == "{}" { return Ok(Cursor { day_start, after_character: None }); }
    let cursor: Cursor = serde_json::from_str(payload)?;
    anyhow::ensure!(cursor.after_character.is_none_or(|id| id > 0), "invalid daily rollover cursor");
    Ok(if cursor.day_start == day_start { cursor } else { Cursor { day_start, after_character: None } })
}
pub async fn seed(ex: &(impl Executor + ?Sized)) -> Result<(), infinity_storage::Error> {
    let now = infinity_core::time::filetime_now();
    jobs::seed(ex, &Job { id: KIND.into(), kind: KIND.into(), due_at: now, payload: "{}".into() }, now).await?;
    Ok(())
}
pub async fn begin(ex: &(impl Executor + ?Sized), job: &Job) -> anyhow::Result<Bounds> {
    anyhow::ensure!(job.id == KIND && job.kind == KIND, "invalid daily rollover job identity");
    let now = infinity_core::time::filetime_now();
    Ok(periods::bounds(ex, now).await?)
}
pub fn select(ids: &mut Vec<i64>, cursor: &Cursor, batch: usize) -> bool {
    ids.retain(|id| *id > 0 && cursor.after_character.is_none_or(|last| *id > last));
    ids.sort_unstable();
    ids.len() > batch
}
pub async fn continuation(ex: &(impl Executor + ?Sized), bounds: &Bounds, more: bool, enabled: impl FnOnce() -> bool, ids: &[i64], batch: usize, now: i64) -> anyhow::Result<Job> {
    let current = periods::bounds(ex, now).await?;
    let (next, due_at) = if current.day_start != bounds.day_start {
        (Cursor { day_start: current.day_start, after_character: None }, now)
    } else if more && enabled() {
        (Cursor { day_start: bounds.day_start, after_character: ids.get(batch - 1).copied() }, now)
    } else {
        (Cursor { day_start: bounds.day_start, after_character: None }, bounds.day_end)
    };
    Ok(Job { id: KIND.into(), kind: KIND.into(), due_at, payload: serde_json::to_string(&next)? })
}

#[cfg(test)] mod tests;
