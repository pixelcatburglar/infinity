//! Character location setup shared by real database test fixtures.
//! Updates only fixture character location and medical home, without
//! requiring an active hull or an expected source location. This is fixture
//! preparation, not a player undock service or a client protocol implementation.

use infinity_storage::Executor;

pub(crate) async fn undock(ex: &(impl Executor + ?Sized), me: i64, system: i64) -> Result<u64, infinity_storage::Error> {
    ex.execute("UPDATE game.characters SET station_id = NULL, solar_system_id = $2 WHERE character_id = $1", &[&me, &system]).await
}

#[cfg(all(feature = "tests-runtime", feature = "tests-ships"))]
pub(crate) async fn home_station(ex: &(impl Executor + ?Sized), me: i64, station: i64) -> Result<u64, infinity_storage::Error> {
    ex.execute("UPDATE game.characters SET home_station_id = $2 WHERE character_id = $1", &[&me, &station]).await
}
