//! Character jump-drive wall-clock deadlines in game.characters.
//! jumpTimers.GetTimers and cynoTravelSvc.py share these persisted values.
//! Expiry is lazy; this DAO neither schedules jobs nor publishes notifications.
use crate::Executor;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timers {
    pub activation: i64,
    pub fatigue: i64,
    pub updated: i64,
}
impl Timers {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { activation: row.get("jump_activation_until"), fatigue: row.get("jump_fatigue_until"), updated: row.get("jump_last_updated") }
    }
}
pub async fn get(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Timers>, crate::Error> {
    Ok(ex.query_opt("SELECT jump_activation_until, jump_fatigue_until, jump_last_updated FROM game.characters WHERE character_id=$1 AND NOT deleted", &[&character]).await?.as_ref().map(Timers::from_row))
}
/// The transfer already locks the character. The deadline guard also refuses a stale admission.
pub async fn set(ex: &(impl Executor + ?Sized), character: i64, timers: Timers) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.characters SET jump_activation_until=$2, jump_fatigue_until=$3, jump_last_updated=$4 WHERE character_id=$1 AND NOT deleted AND jump_activation_until <= $4", &[&character, &timers.activation, &timers.fatigue, &timers.updated]).await? == 1)
}
