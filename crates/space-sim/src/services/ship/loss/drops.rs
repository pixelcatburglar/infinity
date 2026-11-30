//! Frozen per-unit drop draws for residual loss contents. Each physical unit
//! has an independent one-half drop chance, so a stack of `q` units drops
//! `Binomial(q, 1/2)`, never a single coin for the whole stack. Large stacks
//! draw in bounded blocks against one frozen per-node stream so a transaction
//! retry reproduces the same outcome; the whole `i64` quantity never becomes a
//! single `f64` before splitting.

use rand::SeedableRng;
use rand_distr::{Binomial, Distribution};

/// Per-block unit bound. `rand_distr::Binomial` documents reduced low-bit
/// precision above 2^53; blocks stay below that domain entirely.
const BLOCK_UNITS: i64 = 1_i64 << 52;

/// Odd mixing constant separating node streams derived from a frozen seed.
const NODE_SEED_MIX: u64 = 0x9E37_79B9_7F4A_7C15;

/// Draw the dropped unit count of one stack: `quantity` positive units each
/// drop independently with `probability`. `salt` pins the node's position in
/// the loss's frozen draw stream, so equal inputs repeat identically. At most
/// 2048 blocks of `n <= 2^52` cover any positive `i64`; the integer draws sum
/// checked.
pub(crate) fn dropped_units(seed: u64, salt: u64, quantity: i64, probability: f64) -> i64 {
    if quantity <= 0 { return 0; }
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed ^ salt.wrapping_mul(NODE_SEED_MIX));
    let mut remaining = quantity;
    let mut total = 0i64;
    if remaining >= BLOCK_UNITS {
        let distribution = Binomial::new(BLOCK_UNITS as u64, probability)
            .expect("binomial block inside documented domain");
        while remaining >= BLOCK_UNITS {
            total = total.checked_add(distribution.sample(&mut rng) as i64).expect("bounded binomial sum");
            remaining -= BLOCK_UNITS;
        }
    }
    if remaining > 0 {
        let distribution = Binomial::new(remaining as u64, probability)
            .expect("binomial block inside documented domain");
        total = total.checked_add(distribution.sample(&mut rng) as i64).expect("bounded binomial sum");
    }
    total
}
