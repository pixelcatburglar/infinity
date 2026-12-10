//! Guarded ordinary-station headquarters persistence.
//! Mirrors corporation station controls; only game.corporations.station_id changes.
//! Authorization, admission locks and session notifications belong to the corporation service.
use crate::{Executor, Error};

/// The caller holds canonical corporation/member locks and has checked live authority.
pub async fn move_headquarters(ex: &(impl Executor + ?Sized), corp: i64, character: i64, old: i64, station: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.corporations c SET station_id=$4 WHERE corporation_id=$1 AND NOT deleted AND station_id=$3 AND EXISTS (SELECT 1 FROM game.characters ch WHERE ch.character_id=$2 AND ch.corporation_id=c.corporation_id AND NOT ch.deleted AND ch.station_id=$4)", &[&corp,&character,&old,&station]).await? == 1)
}
