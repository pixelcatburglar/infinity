//! Creation timestamps and authorized private character profiles for `charMgr`.
//! Mirrors `ccSvc.py` and `corp_dlg_edit_member.py`, reading `game.characters`.
//! Creation components are UTC; private profiles use live self/same-corporation
//! authorization for active characters. Account data, balances, wire encoding,
//! transactions and notifications are not handled here.

use crate::{Error, Executor};
use tokio_postgres::Row;

pub struct CreationDate {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
    pub microsecond: i32,
}

impl CreationDate {
    fn from_row(row: &Row) -> Self {
        Self {
            year: row.get("year"),
            month: row.get("month"),
            day: row.get("day"),
            hour: row.get("hour"),
            minute: row.get("minute"),
            second: row.get("second"),
            microsecond: row.get("microsecond"),
        }
    }
}

pub async fn creation_date(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<CreationDate>, Error> {
    let row = ex.query_opt(
        "SELECT extract(year FROM created_at AT TIME ZONE 'UTC')::int AS year,
                extract(month FROM created_at AT TIME ZONE 'UTC')::int AS month,
                extract(day FROM created_at AT TIME ZONE 'UTC')::int AS day,
                extract(hour FROM created_at AT TIME ZONE 'UTC')::int AS hour,
                extract(minute FROM created_at AT TIME ZONE 'UTC')::int AS minute,
                floor(extract(second FROM created_at AT TIME ZONE 'UTC'))::int AS second,
                (extract(microseconds FROM created_at AT TIME ZONE 'UTC')::bigint % 1000000)::int AS microsecond
         FROM game.characters WHERE character_id = $1 AND NOT deleted",
        &[&id],
    ).await?;
    Ok(row.as_ref().map(CreationDate::from_row))
}

pub struct PrivateInfo {
    pub character_id: i64,
    pub gender_id: i32,
    pub race_id: i32,
    pub created: i64,
}

impl PrivateInfo {
    fn from_row(row: &Row) -> Self {
        Self {
            character_id: row.get("character_id"),
            gender_id: row.get("gender_id"),
            race_id: row.get("race_id"),
            created: row.get("created"),
        }
    }
}

/// A missing row also covers denied access, without revealing target existence.
pub async fn private_info(
    ex: &(impl Executor + ?Sized),
    requester: i64,
    target: i64,
    second: i64,
    epoch: i64,
) -> Result<Option<PrivateInfo>, Error> {
    let row = ex.query_opt(
        "SELECT target.character_id, target.gender_id, target.race_id,
                (extract(epoch FROM target.created_at) * $3::bigint)::bigint + $4::bigint AS created
         FROM game.characters target
         JOIN game.characters requester ON requester.character_id = $1 AND NOT requester.deleted
         WHERE target.character_id = $2 AND NOT target.deleted
           AND (target.character_id = requester.character_id OR target.corporation_id = requester.corporation_id)",
        &[&requester, &target, &second, &epoch],
    ).await?;
    Ok(row.as_ref().map(PrivateInfo::from_row))
}
