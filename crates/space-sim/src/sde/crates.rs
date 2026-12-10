//! Startup-only native crate loading and embedded authored policy input.
//! Immutable parsing, composition and preview queries live in infinity_sde.
use infinity_storage::Executor;
use infinity_sde::{crates::Crates, types::Types};

const POLICY: &str = include_str!("../../content/crates.jsonl");
const REWARDS: &str = include_str!("../../content/crate_rewards.json");

pub(crate) async fn load(ex: &(impl Executor + ?Sized), types: &Types) -> anyhow::Result<Crates> {
    Crates::from_rows(infinity_storage::dao::sde::crates::load(ex).await?, POLICY, types)?.with_rewards(REWARDS, types)
}

#[cfg(all(test, feature = "tests-sde"))]
mod tests;
