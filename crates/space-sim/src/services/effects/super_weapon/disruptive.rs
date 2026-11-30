//! Disruptive-lance source admission using resident dogma and running siege.
//! `positionalControl.py` supplies the shared point aim; fitting restrictions
//! remain in the shared fitter. No separate activation or resource pipeline.
use std::future::Future;
use crate::services::{combat::Ctx}; use infinity_service::call::{notify_error, CallError};
use infinity_dogma::Key;
use infinity_core::{consts::dogma::disruptive_lance::ATTR_ACTIVATION_REQUIRES_ACTIVE_SIEGE_MODULE, messages};

pub(super) fn validate(cx: &Ctx, fit: &infinity_dogma::Evaluator, module: i64) -> impl Future<Output = Result<(), CallError>> + Send + use<> {
    let hull = super::super::fitting::hull_allowed(fit, module);
    let requires_siege = fit.value(Key::Module(module), ATTR_ACTIVATION_REQUIRES_ACTIVE_SIEGE_MODULE) > 0.0;
    let cx = cx.clone();
    async move {
        if !hull {
            return Err(notify_error(messages::fitting::HULL));
        }
        if !requires_siege { return Ok(()); }
        if source_ready(&cx, module).await { Ok(()) }
        else { Err(notify_error(messages::super_weapon::ACTIVE_SIEGE_REQUIRED)) }
    }
}

pub(in crate::services::effects) async fn source_ready(cx: &Ctx, module: i64) -> bool {
    let ship = cx.ship_id;
    cx.world.with(cx.system_id, move |s| {
        let required = s.resident_fit(ship, |fit, _| (
            fit.dogma.value(Key::Module(module), ATTR_ACTIVATION_REQUIRES_ACTIVE_SIEGE_MODULE) > 0.0,
            super::super::fitting::hull_allowed(&fit.dogma, module)));
        required.is_some_and(|(required, hull)| hull && (!required || super::super::active_cycle::siege_running(s, ship)))
    }).await.unwrap_or(false)
}

#[cfg(all(test, feature = "tests-effects"))]
mod tests;
