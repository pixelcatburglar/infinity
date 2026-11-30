//! Recloner fuel attributes. The quantity lives on the bay module and the fuel
//! type lives on the hull.

/// SDE dgmAttributeTypes: reclonerFuelQuantity. The quantity lives on the bay
/// module (client `dogma/attributes/groups.py` files 3104 under the module
/// charge group), while the published recloner hull row carries the fuel type
/// in 3105.
pub const ATTR_RECLONER_FUEL_QUANTITY: i32 = 3104;
/// SDE dgmAttributeTypes: reclonerFuelType. The fuel type lives on the hull
/// (client `dogma/attributes/groups.py` files 3105 under the ship facility
/// group), so the bay module's default zero never decides the fuel type.
pub const ATTR_RECLONER_FUEL_TYPE: i32 = 3105;
