//! Character location setup shared by real database test fixtures.
//! Updates only `game.characters.station_id` and `solar_system_id`, without
//! requiring an active hull or an expected source location. This is fixture
//! preparation, not a player undock service or a client protocol implementation.

use infinity_storage::Executor;

pub(crate) async fn undock(ex: &(impl Executor + ?Sized), me: i64, system: i64) -> Result<u64, infinity_storage::Error> {
    ex.execute("UPDATE game.characters SET station_id = NULL, solar_system_id = $2 WHERE character_id = $1", &[&me, &system]).await
}
