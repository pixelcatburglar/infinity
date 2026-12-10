//! Calendar event and response persistence for `eve/client/script/ui/services/eveCalendarsvc.py`.
//! Uses `game.calendar_events` and `game.calendar_responses` with current organization membership.
//! Client responses, policy, transactions and notifications remain with callers.

use crate::Executor;
use crate::Error;
use tokio_postgres::Row;

/// Client appConst.eventResponseDeleted.
const RESPONSE_DELETED: i32 = 1;

pub struct EventListRow {
    pub event_id: i64,
    pub owner_id: i64,
    pub event_date: i64,
    pub modified: i64,
    pub duration: i64,
    pub importance: i64,
    pub title: String,
    pub deleted: bool,
}
impl EventListRow {
    fn from_row(r: &Row) -> Self {
        Self {
            event_id: r.get("event_id"),
            owner_id: r.get("owner_id"),
            event_date: r.get("event_date"),
            modified: r.get("modified"),
            duration: r.get("duration"),
            importance: r.get("importance"),
            title: r.get("title"),
            deleted: r.get("deleted"),
        }
    }
}
pub struct Details {
    pub description: String,
    pub creator_id: i64,
    pub owner_id: i64,
}
impl Details {
    fn from_row(r: &Row) -> Self {
        Self { description: r.get("description"), creator_id: r.get("creator_id"), owner_id: r.get("owner_id") }
    }
}
pub struct OwnerDate {
    pub owner_id: i64,
    pub event_date: i64,
}
impl OwnerDate {
    fn from_row(r: &Row) -> Self {
        Self { owner_id: r.get("owner_id"), event_date: r.get("event_date") }
    }
}
pub struct EventResponse {
    pub event_id: i64,
    pub status: i64,
}
impl EventResponse {
    fn from_row(r: &Row) -> Self { Self { event_id: r.get("event_id"), status: r.get("status") } }
}
pub struct CharacterResponse {
    pub char_id: i64,
    pub status: i64,
}
impl CharacterResponse {
    fn from_row(r: &Row) -> Self { Self { char_id: r.get("char_id"), status: r.get("status") } }
}

// Personal invitations grant access only to personal owners. Organization responses
// record an answer, never a permanent membership grant.
const VISIBLE: &str = "WITH visible AS (
    SELECT e.*, ch.character_id AS viewer FROM game.calendar_events e
    JOIN game.characters ch ON ($1::bigint IS NULL OR ch.character_id = $1) AND NOT ch.deleted
    LEFT JOIN game.corporations c ON c.corporation_id = ch.corporation_id AND NOT c.deleted
    LEFT JOIN game.alliances a ON a.alliance_id = c.alliance_id AND NOT a.deleted AND NOT a.closing
    WHERE e.owner_id = ch.character_id OR e.owner_id = c.corporation_id OR e.owner_id = a.alliance_id
       OR (e.owner_id = e.creator_id AND EXISTS (
           SELECT 1 FROM game.calendar_responses r
           WHERE r.event_id = e.event_id AND r.char_id = ch.character_id AND r.status <> $2))) ";

pub async fn visible(ex: &impl Executor, event: i64, me: i64, deleted: i32) -> Result<bool, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{VISIBLE}SELECT event_id FROM visible WHERE event_id = $3"));
    Ok(ex.query_opt(&SQL, &[&me, &deleted, &event]).await?.is_some())
}

pub async fn audience(ex: &impl Executor, event: i64, deleted: i32) -> Result<Vec<i64>, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{VISIBLE}SELECT viewer FROM visible WHERE event_id = $3 ORDER BY viewer"));
    let rows = ex.query(&SQL, &[&Option::<i64>::None, &deleted, &event]).await?;
    Ok(rows.iter().map(|r| r.get("viewer")).collect())
}

pub async fn lock_event(ex: &impl Executor, event: i64) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT event_id FROM game.calendar_events WHERE event_id = $1 AND NOT deleted FOR UPDATE", &[&event]).await?.is_some())
}

pub async fn reset_responses(ex: &impl Executor, event: i64, undecided: i32, accepted: i32, maybe: i32) -> Result<(), Error> {
    ex.execute("UPDATE game.calendar_responses r SET status = $2 FROM game.calendar_events e
        WHERE r.event_id = $1 AND e.event_id = r.event_id AND r.char_id <> e.owner_id AND r.status IN ($3, $4)",
        &[&event, &undecided, &accepted, &maybe]).await?;
    Ok(())
}

pub async fn event_list(
    ex: &impl Executor, me: i64, corp: i64, month: i32, year: i32,
    deleted: i32, epoch: i64, second: i64,
) -> Result<Vec<EventListRow>, Error> {
    let _ = corp; // Current membership is authoritative, not the caller's session.
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{VISIBLE}
        SELECT event_id, owner_id, event_date, modified, duration::bigint, importance::bigint, title, deleted
        FROM visible WHERE extract(month FROM to_timestamp((event_date - $5::bigint) / ($6::bigint)::numeric))::int = $3
          AND extract(year FROM to_timestamp((event_date - $5::bigint) / ($6::bigint)::numeric))::int = $4
        ORDER BY event_date, event_id"));
    let rows = ex.query(&SQL, &[&me, &deleted, &month, &year, &epoch, &second]).await?;
    Ok(rows.iter().map(EventListRow::from_row).collect())
}
pub async fn invitees(ex: &impl Executor, event: i64, deleted: i32) -> Result<Vec<i64>, Error> {
    let rows = ex.query(
        "SELECT char_id FROM game.calendar_responses WHERE event_id = $1 AND status <> $2",
        &[&event, &deleted],
    ).await?;
    Ok(rows.iter().map(|r| r.get::<_, i64>("char_id")).collect())
}
pub struct NewEvent<'a> {
    pub owner: i64,
    pub creator: i64,
    pub when: i64,
    pub duration: i32,
    pub title: &'a str,
    pub description: &'a str,
    pub importance: i32,
    pub modified: i64,
}
pub async fn create(ex: &impl Executor, e: &NewEvent<'_>) -> Result<i64, Error> {
    let row = ex.query_one(
        "INSERT INTO game.calendar_events (owner_id, creator_id, event_date, duration, title, description, importance, modified)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING event_id",
        &[&e.owner, &e.creator, &e.when, &e.duration, &e.title, &e.description, &e.importance, &e.modified],
    ).await?;
    Ok(row.get::<_, i64>("event_id"))
}
pub async fn initial_responses(
    ex: &impl Executor, event: i64, me: i64, guests: &[i64], undecided: i32, accepted: i32,
) -> Result<(), Error> {
    let mut responses: Vec<_> = guests.iter().map(|&g| (g, undecided)).collect();
    responses.push((me, accepted));
    responses.sort_unstable_by_key(|&(char_id, _)| char_id);
    for (char_id, status) in responses {
        if char_id == me {
            ex.execute(
                "INSERT INTO game.calendar_responses (event_id, char_id, status) VALUES ($1, $2, $3)",
                &[&event, &char_id, &status],
            ).await?;
        } else {
            insert_response(ex, event, char_id, status).await?;
        }
    }
    Ok(())
}
pub async fn owner(ex: &impl Executor, event: i64) -> Result<Option<i64>, Error> {
    let row = ex.query_opt("SELECT owner_id FROM game.calendar_events WHERE event_id = $1", &[&event]).await?;
    Ok(row.as_ref().map(|r| r.get::<_, i64>("owner_id")))
}
pub async fn details(ex: &impl Executor, event: i64) -> Result<Option<Details>, Error> {
    let row = ex.query_opt("SELECT description, creator_id, owner_id FROM game.calendar_events WHERE event_id = $1", &[&event]).await?;
    Ok(row.as_ref().map(Details::from_row))
}
pub async fn owner_date(ex: &impl Executor, event: i64) -> Result<Option<OwnerDate>, Error> {
    let row = ex.query_opt("SELECT owner_id, event_date FROM game.calendar_events WHERE event_id = $1", &[&event]).await?;
    Ok(row.as_ref().map(OwnerDate::from_row))
}
pub struct EditEvent<'a> {
    pub event: i64,
    pub when: i64,
    pub duration: i32,
    pub title: &'a str,
    pub description: &'a str,
    pub importance: i32,
    pub modified: i64,
}
pub async fn edit(ex: &impl Executor, e: &EditEvent<'_>) -> Result<u64, Error> {
    ex.execute(
        "UPDATE game.calendar_events SET event_date = $2, duration = $3, title = $4, description = $5, importance = $6, modified = $7 WHERE event_id = $1 AND NOT deleted",
        &[&e.event, &e.when, &e.duration, &e.title, &e.description, &e.importance, &e.modified],
    ).await
}
pub async fn delete_event(ex: &impl Executor, event: i64, modified: i64) -> Result<u64, Error> {
    ex.execute("UPDATE game.calendar_events SET deleted = true, modified = $2 WHERE event_id = $1 AND NOT deleted", &[&event, &modified]).await
}
pub async fn delete_response(ex: &impl Executor, event: i64, me: i64, status: i32) -> Result<u64, Error> {
    ex.execute("UPDATE game.calendar_responses SET status = $3 WHERE event_id = $1 AND char_id = $2", &[&event, &me, &status]).await
}
pub async fn set_response(ex: &impl Executor, event: i64, me: i64, status: i32) -> Result<u64, Error> {
    ex.execute(
        "INSERT INTO game.calendar_responses (event_id, char_id, status) VALUES ($1, $2, $3) ON CONFLICT (event_id, char_id) DO UPDATE SET status = $3",
        &[&event, &me, &status],
    ).await
}
pub async fn character_responses(ex: &impl Executor, me: i64) -> Result<Vec<EventResponse>, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{VISIBLE}SELECT r.event_id, r.status::bigint FROM game.calendar_responses r JOIN visible e ON e.event_id = r.event_id WHERE r.char_id = $1"));
    let rows = ex.query(&SQL, &[&me, &RESPONSE_DELETED]).await?;
    Ok(rows.iter().map(EventResponse::from_row).collect())
}
pub async fn event_responses(ex: &impl Executor, event: i64) -> Result<Vec<CharacterResponse>, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{VISIBLE}SELECT r.char_id, r.status::bigint FROM game.calendar_responses r JOIN visible e ON e.event_id = r.event_id AND e.viewer = r.char_id WHERE r.event_id = $3 ORDER BY r.char_id"));
    let rows = ex.query(&SQL, &[&Option::<i64>::None, &RESPONSE_DELETED, &event]).await?;
    Ok(rows.iter().map(CharacterResponse::from_row).collect())
}
pub async fn add_response(ex: &impl Executor, event: i64, char_id: i64, status: i32) -> Result<u64, Error> {
    insert_response(ex, event, char_id, status).await
}
async fn insert_response(ex: &impl Executor, event: i64, char_id: i64, status: i32) -> Result<u64, Error> {
    ex.execute(
        "INSERT INTO game.calendar_responses (event_id, char_id, status) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        &[&event, &char_id, &status],
    ).await
}
pub async fn remove_responses(ex: &impl Executor, event: i64, gone: &[i64], me: i64) -> Result<u64, Error> {
    ex.execute(
        "DELETE FROM game.calendar_responses WHERE event_id = $1 AND char_id = ANY($2) AND char_id <> $3",
        &[&event, &gone, &me],
    ).await
}
