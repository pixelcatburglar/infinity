//! Deterministic extraction inputs shared by real mining delivery consumers.
//! Only rounding draws are fixed; real asteroid stock, custody, hold capacity,
//! quantity transfer, ledger and source commit remain in the production operation.
use crate::{services::mining::rounding,space::drone::PendingMining};
pub(in crate::services) fn mining_intent(rock:i64,type_id:i32,unit_volume:f64,units:f64)->PendingMining{
    PendingMining{
        rock,type_id,unit_volume,
        inputs:rounding::MiningInputs{clamp_factor:1.0,volume:unit_volume*units,waste_volume_multiplier:0.0,waste_probability:0.0,crit_quantity_multiplier:0.0,crit_probability:0.0,efficiency:1.0},
        draws:rounding::MiningDraws{waste_check:0,normal_round:0.5,waste_round:0.5,crit_check:0.5,crit_round:0.5},
    }
}
