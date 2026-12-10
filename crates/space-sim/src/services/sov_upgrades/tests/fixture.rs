//! Shared lawful claimed Hub and online capacity scene for upgrade acceptance.
//! Reuses the sovereignty identity/cleanup and existing completed-claim/orbital
//! prerequisites. Resource state enters actors through production recovery;
//! upgrade installation, allocation and site production remain real operations.
use super::{fixture::Fixture, skyhook_fixture, workforce_flow};

pub(super) async fn claimed_capacity(f: &Fixture) -> (i64, i64) {
    historical_capacity(f, infinity_core::time::filetime_now()).await
}

/// Establish the claim's original timestamp as part of its complete initial state.
pub(super) async fn historical_capacity(f: &Fixture, claimed_at: i64) -> (i64, i64) {
    capacity(f, claimed_at, None).await
}

/// Supply only the native initial orbitals required by a site's actual budget.
pub(super) async fn historical_site_capacity(f: &Fixture, claimed_at: i64, min_power: i64, min_workforce: i64) -> (i64, i64) {
    capacity(f, claimed_at, Some((min_power, min_workforce))).await
}

async fn capacity(f: &Fixture, claimed_at: i64, minimum: Option<(i64, i64)>) -> (i64, i64) {
    let system = f.ids.systems[0];
    let hub = workforce_flow::scene::claimed_at(f, &[system], claimed_at).await[0].0;
    let (_, orbital_item) = skyhook_fixture::historical_capacity_ready(f, system, claimed_at).await;
    if let Some((min_power, min_workforce)) = minimum {
        let definitions = crate::services::skyhooks::production::current().unwrap();
        let star_power = f.resources.sde.map.celestials(system).find_map(|body|
            definitions.resources.stars.binary_search_by_key(&body.item_id,|star|star.star).ok().map(|index|definitions.resources.stars[index].power))
            .expect("claimed system has a retained native star resource definition");
        loop {
            let (power, workforce) = crate::services::skyhooks::queries::local_harvest(&f.resources.db, system, &definitions).await.unwrap();
            if star_power + power >= min_power && workforce >= min_workforce { break; }
            skyhook_fixture::historical_capacity_ready(f, system, claimed_at).await;
        }
    }
    crate::services::skyhooks::recovery::restore(&f.resources.db, &f.resources.sde, &f.resources.world).await.unwrap();
    (hub, orbital_item)
}
