//! CharacterSkillEntry wire projection for real and effective skill state.
use super::training; use infinity_service::call::CallError;
use infinity_core::time::filetime_now;
use infinity_sde::Sde;
use marshal::Value;
use infinity_storage::Executor;
use infinity_service::call::db_err;

pub async fn queue_and_free_points(db: &(impl Executor + ?Sized), identity: &infinity_service::identity::Identity) -> Result<Value, CallError> {
    let free = infinity_storage::dao::characters::attributes::free_points(db, identity.char_id).await.map_err(db_err)?;
    let rows = training::queue_list(identity, db).await?;
    Ok(Value::tuple([training::queue_value(&rows), Value::Int(free)]))
}

pub async fn free_points(db: &(impl Executor + ?Sized), character: i64) -> Result<Value, CallError> {
    infinity_storage::dao::characters::attributes::free_points(db, character).await.map(Value::Int).map_err(db_err)
}

pub async fn total_points(db: &(impl Executor + ?Sized), character: i64) -> Result<Value, CallError> {
    infinity_storage::dao::skills::training::total(db, character).await.map(Value::Int).map_err(db_err)
}

const CHARACTER_SKILL_ENTRY: &str =
    "characterskills.common.character_skill_entry.CharacterSkillEntry";

/// Encode a stable full-state skill entry. `None` means no persisted training.
pub fn skill_info(
    sde: &Sde,
    type_id: i32,
    trained_level: Option<i32>,
    trained_points: Option<i64>,
    virtual_level: Option<i32>,
    now: i64,
) -> Value {
    Value::reduce(
        CHARACTER_SKILL_ENTRY,
        vec![
            Value::Int(type_id as i64),
            trained_level.map_or(Value::None, |level| Value::Int(level as i64)),
            trained_points.map_or(Value::None, Value::Int),
            Value::Float(training::skill_type(sde, type_id).rank),
            virtual_level.map_or(Value::None, |level| Value::Int(level as i64)),
        ],
        Some(Value::dict([("timeStamp", Value::Int(now))])),
    )
}

/// Encode a changed/deleted entry. Virtual-only changes use the client's
/// negative marker so it enters `GetCopyWithNewSkillPoints(None)`.
pub fn incremental_skill_info(
    sde: &Sde,
    type_id: i32,
    trained_level: Option<i32>,
    trained_points: Option<i64>,
    virtual_level: Option<i32>,
    now: i64,
) -> Value {
    let (level, points) = match (trained_level, trained_points, virtual_level) {
        (None, None, Some(_)) => (Some(-1), Some(-1)),
        (None, None, None) => (Some(-1), Some(-1)),
        (level, points, _) => (level, points),
    };
    skill_info(sde, type_id, level, points, virtual_level, now)
}

pub async fn skills_dict(db: &(impl infinity_storage::Executor + ?Sized), sde: &Sde, char_id: i64) -> Result<Value, CallError> {
    let now = filetime_now();
    let snapshot = infinity_service::skills::snapshot_at(db, sde, char_id, now).await?;
    let training = training::in_training_sp(db, char_id, now).await?;
    let mut entries = Vec::new();
    for (type_id, entry) in snapshot.iter() {
        let (trained_level, mut points) = entry.trained.as_ref()
            .map(|skill| (Some(skill.level), Some(skill.skill_points)))
            .unwrap_or((None, None));
        if let Some((training_type, trained_points)) = training {
            if training_type == type_id {
                points = points.map(|stored| stored.max(trained_points));
            }
        }
        entries.push((
            Value::Int(type_id as i64),
            skill_info(sde, type_id, trained_level, points, entry.virtual_level, now),
        ));
    }
    Ok(Value::Dict(entries))
}

