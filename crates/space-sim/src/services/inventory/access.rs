//! Inventory container binding and corporate custody authorization for
//! `eve/client/script/environment/invCache.py`. Uses `game.items` ancestry and
//! corporate membership and role records; foreign shared-bay permissions are not
//! modelled. Office custody is state-independent identity, but access also
//! requires a currently active lease: an impounded or released office denies
//! instead of falling through to a personal container.
use super::{CONTAINER_CORP_MARKET, CONTAINER_HANGAR};
use marshal::Value;
/// Which container a bound inventory lists.
#[derive(Clone)]
pub(crate) enum Container {
    /// The character's hangar in a station.
    Hangar { station_id: i64, owner_id: i64 },
    /// Corporation-owned deliveries at a station.
    Deliveries { station_id: i64, owner_id: i64, flag: i32 },
    /// Any item acting as a container (ship, character, can...).
    Item(i64),
}

pub(super) fn container_of(params: Option<&Value>) -> Option<Container> {
    let p = params?.items()?;
    match p {
        [Value::Int(station), Value::Int(CONTAINER_HANGAR), Value::Int(owner)] => {
            Some(Container::Hangar { station_id: *station, owner_id: *owner })
        }
        [Value::Int(station), Value::Int(CONTAINER_CORP_MARKET), Value::Int(owner)] => {
            Some(Container::Deliveries { station_id: *station, owner_id: *owner, flag: infinity_core::consts::FLAG_CORP_DELIVERIES })
        }
        [Value::Int(station), Value::Int(infinity_core::consts::CONTAINER_CAPSULEER_DELIVERIES), Value::Int(owner)] => {
            Some(Container::Deliveries { station_id: *station, owner_id: *owner, flag: infinity_core::consts::FLAG_CAPSULEER_DELIVERIES })
        }
        [Value::Int(item)] => Some(Container::Item(*item)),
        _ => None,
    }
}

