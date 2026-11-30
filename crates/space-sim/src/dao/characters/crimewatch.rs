//! Character-location queries used only by the owning server fixture domains.
//! Uses game.characters without moving fixture support into production storage.

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-ships", feature = "tests-effects", feature = "tests-services", feature = "tests-content")))]
use {infinity_storage::{Executor, Error}, tokio_postgres::Row};

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-ships", feature = "tests-effects", feature = "tests-services", feature = "tests-content")))]
struct Location {
    solar_system_id: Option<i64>,
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-ships", feature = "tests-effects", feature = "tests-services", feature = "tests-content")))]
impl Location {
    fn from_row(r: &Row) -> Self {
        Self { solar_system_id: r.get("solar_system_id") }
    }
}

#[cfg(all(test, any(feature = "tests-combat", feature = "tests-economy", feature = "tests-ships", feature = "tests-effects", feature = "tests-services", feature = "tests-content")))]
pub(crate) async fn solar_system(ex: &(impl Executor + ?Sized), char_id: i64) -> Result<Option<i64>, Error> {
    let row = ex.query_opt("SELECT solar_system_id FROM game.characters WHERE character_id = $1", &[&char_id]).await?;
    Ok(row.as_ref().and_then(|r| Location::from_row(r).solar_system_id))
}

