//! Closed alliance governance, admission, rows and ordered notification policy.
//! Mirrors the alliance registry client using game alliance and corporation DAOs.
//! Live sovereignty admission, law barriers and World publication remain upper adapters.
use infinity_service::corporation::membership;
use infinity_storage::dao::alliances as dao;
use infinity_service::values::crowset; use infinity_service::call::{db_err, notify_error, Call, CallError, CallResult};
use infinity_core::consts::ROLE_DIRECTOR;
use infinity_storage::Executor;
use infinity_service::outbox::Notifications;
use runtime::AllianceEffects;
use infinity_core::messages;
use marshal::{DbRowDescriptor, DbType, Value};

pub mod alliance_registry;
pub mod admission;
pub mod policy;
pub mod billing;
pub mod runtime;
pub mod closure;

/// Client appConst.allianceApplicationNew.
pub const APP_NEW: i32 = 1;
/// Client appConst.allianceApplicationAccepted.
pub const APP_ACCEPTED: i32 = 2;
/// Client appConst.allianceApplicationEffective.
pub const APP_EFFECTIVE: i32 = 3;
/// Client appConst.allianceApplicationRejected.
pub const APP_REJECTED: i32 = 4;
/// Server policy: default number of ranked alliances returned.
const DEFAULT_RANKED_LIMIT: i64 = 100;
/// Server policy: maximum number of ranked alliances returned.
const MAX_RANKED_LIMIT: i64 = 1000;
/// Server suggestion algorithm: maximum ticker or short-name length.
const SUGGESTION_MAX_LENGTH: usize = 5;
/// Server suggestion algorithm: fallback compact-name lengths.
const SUGGESTION_FALLBACK_LENGTHS: [usize; 2] = [4, 3];
/// Server suggestion algorithm: minimum returned name length.
const SUGGESTION_MIN_LENGTH: usize = 2;

/// A director of the alliance's executor corporation.
pub async fn executor_director(db: &(impl Executor + ?Sized), me: i64, alliance: i64) -> Result<bool, CallError> {
    let Some(authority) = infinity_service::corporation::load(db, me).await? else { return Ok(false) };
    let executor = dao::executor_corp(db, alliance).await.map_err(db_err)?;
    Ok(authority.live && executor == Some(authority.corporation) && authority.roles[0] & ROLE_DIRECTOR != 0)
}

/// `dbutil.CIndexedRowset(header, column)` filled with `rows` keyed by their `column` value.
pub(crate) fn indexed_rowset(header: &DbRowDescriptor, column: &str, rows: Vec<(i64, Value)>) -> Value {
    Value::Reduce {
        data: Box::new(Value::tuple([
            Value::global("carbon.common.script.sys.crowset.CIndexedRowset"),
            Value::tuple([header.to_value(), Value::str(column)]),
        ])),
        list: vec![],
        dict: rows.into_iter().map(|(k, row)| (Value::Int(k), row)).collect(),
    }
}

/// An OnAlliance*Changed `change`: {column: (old, new)}; a missing side is an added or
/// removed row.
pub(crate) fn change(columns: &[&str], old: Option<&[Value]>, new: Option<&[Value]>) -> Value {
    let side = |v: Option<&[Value]>, i: usize| v.and_then(|v| v.get(i)).cloned().unwrap_or(Value::None);
    Value::dict(columns.iter().enumerate().map(|(i, c)| (*c, Value::tuple([side(old, i), side(new, i)]))))
}

// ---------------------------------------------------------------- rows

const ALLIANCE_COLUMNS: &[&str] = &[
    "allianceID",
    "allianceName",
    "shortName",
    "executorCorpID",
    "creatorCorpID",
    "creatorCharID",
    "warFactionID",
    "description",
    "url",
    "startDate",
    "memberCount",
    "corporationCount",
    "dictatorial",
    "allowWar",
    "currentCapital",
    "deleted",
];

pub(crate) fn alliance_header() -> DbRowDescriptor {
    DbRowDescriptor::new([
        ("allianceID", DbType::I4),
        ("allianceName", DbType::WStr),
        ("shortName", DbType::WStr),
        ("executorCorpID", DbType::I4),
        ("creatorCorpID", DbType::I4),
        ("creatorCharID", DbType::I4),
        ("warFactionID", DbType::I4),
        ("description", DbType::WStr),
        ("url", DbType::WStr),
        ("startDate", DbType::FileTime),
        ("memberCount", DbType::I4),
        ("corporationCount", DbType::I4),
        ("dictatorial", DbType::Bool),
        ("allowWar", DbType::Bool),
        ("currentCapital", DbType::I4),
        ("deleted", DbType::Bool),
    ])
}


pub(crate) fn alliance_line(r: dao::Alliance) -> Vec<Value> {
    vec![
        Value::Int(r.id),
        Value::unicode(r.name),
        Value::unicode(r.short_name),
        r.executor.map(Value::Int).unwrap_or(Value::None),
        Value::Int(r.creator_corp),
        Value::Int(r.creator_char),
        Value::None,
        Value::unicode(r.description),
        Value::unicode(r.url),
        Value::Int(r.created),
        Value::Int(r.pilots),
        Value::Int(r.corporations),
        Value::Bool(r.dictatorial),
        Value::Bool(true),
        Value::None,
        Value::Bool(r.deleted),
    ]
}

pub(crate) async fn alliance_line_of(db: &(impl Executor + ?Sized), alliance: i64) -> Result<Option<Vec<Value>>, CallError> {
    let Some(row) = dao::alliance(db, alliance).await.map_err(db_err)? else { return Ok(None); };
    let policy = infinity_storage::dao::sovereignty::policy::read(db, alliance).await.map_err(db_err)?;
    let mut line = alliance_line(row);
    line[14] = policy.and_then(|p| p.current_capital_system).map_or(Value::None, Value::Int);
    Ok(Some(line))
}

pub(crate) async fn alliance_row(db: &(impl Executor + ?Sized), alliance: i64) -> CallResult {
    Ok(alliance_line_of(db, alliance).await?.map(|line| alliance_header().row(&line)).unwrap_or(Value::None))
}

const MEMBER_COLUMNS: &[&str] = &["corporationID", "allianceID", "chosenExecutorID", "startDate", "deleted"];

pub(crate) fn member_header() -> DbRowDescriptor {
    DbRowDescriptor::new([
        ("corporationID", DbType::I4),
        ("allianceID", DbType::I4),
        ("chosenExecutorID", DbType::I4),
        ("startDate", DbType::FileTime),
        ("deleted", DbType::Bool),
    ])
}

/// (corporationID, line) of each member corporation.
pub(crate) async fn member_lines(db: &(impl Executor + ?Sized), alliance: i64) -> Result<Vec<(i64, Vec<Value>)>, CallError> {
    let rows = dao::members(db, alliance).await.map_err(db_err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let corp = r.corporation;
            let line = vec![
                Value::Int(corp),
                Value::Int(alliance),
                r.chosen_executor.map(Value::Int).unwrap_or(Value::None),
                Value::Int(r.joined),
                Value::Bool(false),
            ];
            (corp, line)
        })
        .collect())
}

const APPLICATION_COLUMNS: &[&str] = &["allianceID", "corporationID", "applicationText", "applicationDateTime", "state"];

pub(crate) fn application_header() -> DbRowDescriptor {
    DbRowDescriptor::new([
        ("allianceID", DbType::I4),
        ("corporationID", DbType::I4),
        ("applicationText", DbType::WStr),
        ("applicationDateTime", DbType::FileTime),
        ("state", DbType::I4),
    ])
}


pub(crate) fn application_line(r: dao::Application) -> Vec<Value> {
    vec![
        Value::Int(r.alliance),
        Value::Int(r.corporation),
        Value::unicode(r.text),
        Value::Int(r.created),
        Value::Int(r.state as i64),
    ]
}

pub(crate) async fn application_line_of(db: &(impl Executor + ?Sized), alliance: i64, corp: i64) -> Result<Option<Vec<Value>>, CallError> {
    Ok(dao::application(db, alliance, corp).await.map_err(db_err)?.map(application_line))
}

const RELATIONSHIP_COLUMNS: &[&str] = &["toID", "relationship"];

pub(crate) fn relationship_header() -> DbRowDescriptor {
    DbRowDescriptor::new([("toID", DbType::I4), ("relationship", DbType::I4)])
}

// ---------------------------------------------------------------- notifications

/// Every non-deleted character of the corporations in `alliance`, or of `corp` alone.
pub(crate) async fn pilots(db: &(impl Executor + ?Sized), alliance: Option<i64>, corp: Option<i64>) -> Result<Vec<i64>, CallError> {
    dao::pilots(db, alliance, corp).await.map_err(db_err)
}

/// Tell the alliance's online members (and `also_corp`'s) about a change.
pub(crate) async fn queue_tell(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, also_corp: Option<i64>, event: &str, args: Vec<Value>) -> Result<(), CallError> {
    for char_id in pilots(db, Some(alliance), also_corp).await? {
        outbox.notify_pilot(char_id, event, args.clone());
    }
    Ok(())
}


pub(crate) async fn queue_alliance_changed(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, old: Option<Vec<Value>>) -> Result<(), CallError> {
    let new = alliance_line_of(db, alliance).await?;
    let ch = change(ALLIANCE_COLUMNS, old.as_deref(), new.as_deref());
    queue_tell(db, outbox, alliance, None, "OnAllianceChanged", vec![Value::Int(alliance), ch]).await
}


pub(crate) async fn queue_application_changed(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, corp: i64, old: Option<Vec<Value>>) -> Result<(), CallError> {
    let new = application_line_of(db, alliance, corp).await?;
    let ch = change(APPLICATION_COLUMNS, old.as_deref(), new.as_deref());
    queue_tell(db, outbox, alliance, Some(corp), "OnAllianceApplicationChanged", vec![Value::Int(alliance), Value::Int(corp), ch]).await
}


pub(crate) async fn queue_member_changed(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, corp: i64, old: Option<Vec<Value>>) -> Result<(), CallError> {
    let new = member_lines(db, alliance).await?.into_iter().find(|(c, _)| *c == corp).map(|(_, l)| l);
    let ch = change(MEMBER_COLUMNS, old.as_deref(), new.as_deref());
    queue_tell(db, outbox, alliance, Some(corp), "OnAllianceMemberChanged", vec![Value::Int(alliance), Value::Int(corp), ch]).await
}


/// Publish the newly founded alliance after its founder's session change.
pub(crate) async fn queue_founded(db: &(impl Executor + ?Sized), outbox: &mut impl Notifications, alliance: i64, corp: i64) -> Result<(), CallError> {
    queue_member_changed(db, outbox, alliance, corp, None).await?;
    queue_alliance_changed(db, outbox, alliance, None).await
}

/// Put `corp` in `alliance` (or none): history, and every member's session.
pub(crate) async fn set_alliance<O: AllianceEffects>(db: &(impl Executor + ?Sized), outbox: &mut O, corp: i64, alliance: Option<i64>, now: i64, admitted: &O::Admitted) -> Result<(), CallError> {
    outbox.apply_alliance_change(db, corp, now, admitted).await?;
    if dao::set_corporation_alliance(db, corp, alliance, now).await.map_err(db_err)? == 0 {
        return Err(notify_error(messages::TARGET_CORP_ALREADY_IN_ALLIANCE));
    }
    dao::insert_history(db, corp, alliance, now, infinity_core::time::filetime_now()).await.map_err(db_err)?;
    let value = alliance.map(Value::Int).unwrap_or(Value::None);
    let members = pilots(db, None, Some(corp)).await?;
    outbox.invalidate_sources(db, &members).await?;
    for char_id in members {
        outbox.notify_pilot(char_id, "__session", vec![Value::tuple([Value::str("allianceid"), value.clone()])]);
    }
    Ok(())
}

// ---------------------------------------------------------------- membership



/// Take `corp` out of its alliance: a new executor if it was one, or the alliance closes
/// with its last member.
pub(crate) async fn leave_alliance<O: AllianceEffects>(db: &(impl Executor + ?Sized), outbox: &mut O, corp: i64, now: i64, admitted: &O::Admitted, rules: &policy::Policy) -> Result<(), CallError> {
    let Some(r) = dao::corporation_membership(db, corp).await.map_err(db_err)?
    else {
        return Ok(());
    };
    let (alliance, executor) = (r.alliance, r.executor);
    let old_members = member_lines(db, alliance).await?;
    let old_member = old_members.iter().find(|(c, _)| *c == corp).map(|(_, l)| l.clone());
    let old_alliance = alliance_line_of(db, alliance).await?;
    let ch = change(MEMBER_COLUMNS, old_member.as_deref(), None);
    let recipients = pilots(db, Some(alliance), Some(corp)).await?;
    set_alliance(db, outbox, corp, None, now, admitted).await?;
    for &char_id in &recipients {
        outbox.notify_pilot(char_id, "OnAllianceMemberChanged", vec![Value::Int(alliance), Value::Int(corp), ch.clone()]);
    }
    dao::clear_support(db, alliance, corp).await.map_err(db_err)?;
    for (id, line) in old_members {
        if id != corp && line.get(2).and_then(Value::as_int) == Some(corp) {
            queue_member_changed(db, outbox, alliance, id, Some(line)).await?;
        }
    }
    let remaining = dao::members(db, alliance).await.map_err(db_err)?;
    if remaining.is_empty() {
        closure::close_empty(db, outbox, alliance, now).await?;
    } else {
        let mut backing = std::collections::HashMap::<i64, i64>::new();
        for member in &remaining {
            if let Some(candidate) = member.chosen_executor { *backing.entry(candidate).or_default() += 1; }
        }
        let total = i64::try_from(remaining.len()).map_err(db_err)?;
        let majority = backing.into_iter().find(|(candidate, votes)| rules.voting.elects(*votes, total)
            && remaining.iter().any(|member| member.corporation == *candidate)).map(|(candidate, _)| candidate);
        let next = match majority {
            Some(candidate) => Some(candidate),
            None if executor.is_some_and(|id| remaining.iter().any(|member| member.corporation == id)) => executor,
            None => match rules.succession {
                policy::Succession::RetainOrOldestContinuousMember => dao::next_executor(db, alliance).await.map_err(db_err)?,
            },
        };
        if let Some(next) = next { dao::set_executor(db, alliance, next).await.map_err(db_err)?; }
    }
    let new_alliance = alliance_line_of(db, alliance).await?;
    let changed = change(ALLIANCE_COLUMNS, old_alliance.as_deref(), new_alliance.as_deref());
    for char_id in recipients {
        outbox.notify_pilot(char_id, "OnAllianceChanged", vec![Value::Int(alliance), changed.clone()]);
    }
    Ok(())
}



/// Server suggestion algorithm shared by corporation tickers and alliance short names.
pub fn suggested_names(name: &str) -> Vec<String> {
    let initials: String = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_ascii_alphanumeric())).collect::<String>().to_uppercase();
    let compact: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    let mut out: Vec<String> = vec![];
    for t in [initials.chars().take(SUGGESTION_MAX_LENGTH).collect::<String>(), compact.chars().take(SUGGESTION_MAX_LENGTH).collect(), compact.chars().take(SUGGESTION_FALLBACK_LENGTHS[0]).collect(), compact.chars().take(SUGGESTION_FALLBACK_LENGTHS[1]).collect()] {
        if t.len() >= SUGGESTION_MIN_LENGTH && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}