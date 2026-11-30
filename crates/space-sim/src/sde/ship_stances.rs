//! Startup adapter for the shared tactical-stance table's deployed-SDE closure.
use infinity_sde::{dogma::Dogma, types::Types};

pub(crate) fn validate(types: &Types, dogma: &Dogma) -> anyhow::Result<()> {
    infinity_sde::ship_stances::validate(types, dogma)
}

#[cfg(all(test, feature = "tests-sde"))]
mod tests;
