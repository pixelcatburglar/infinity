//! Real root-dispatch consumers for fittingSvc.DoFitManyShips.
//! Uses the shared station inventory fixture and real SDE/game rows. Expectations
//! are frozen before FitShips; no helper-only RPC or database fault injection.
mod capture;
mod flows;
