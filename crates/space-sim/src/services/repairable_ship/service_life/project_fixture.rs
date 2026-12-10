//! Conservative pre-wear input; the inclusive random upper bound covers every loss seed.
pub(in crate::services) fn exhausting_wear(config:&infinity_sde::repairable_ship::RepairableShip)->(f64,f64){
    let max=config.max_life();
    let bound=config.max_reduce()-(super::LOW_LIFE_RANDOM_MAX.powi(2)*super::LOW_LIFE_QUADRATIC).trunc();
    let prior=max-bound;
    assert!(bound.is_finite()&&bound>0.0&&bound<=config.max_reduce()
        &&prior>=0.0&&prior<max&&max-prior<=bound);
    (prior,max-prior)
}
