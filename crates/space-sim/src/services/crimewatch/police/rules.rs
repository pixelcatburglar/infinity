//! Faction-police thresholds and SDE-validated empire fleets.
//! Mirrors crimewatchSvc.GetSecurityWhereAttacked and appConst.contactBadStanding.
//! Reads only startup SDE types/factions; no CONCORD group or invented hulls.
use infinity_core::consts::{GROUP_CAPSULE, dogma::{ATTR_ENTITY_MISSILE_TYPE, ATTR_STRUCTURE_HP}};
use crate::services::combat::ATTR_DAMAGE;
use infinity_sde::{Sde, types::TypeData};

/// SDE groupPoliceDrone, distinct from groupConcordDrone (301).
pub(super) const GROUP_POLICE: i32 = 182;
/// Client high-security classification before display rounding.
const HIGH_SECURITY: f64 = 0.45;
/// Client display security precision.
const SECURITY_SCALE: f64 = 10.0;
/// appConst.contactBadStanding.
const BAD_STANDING: f64 = -5.0;
/// crimewatchSvc.GetSecurityWhereAttacked: character and displayed system thresholds.
const THRESHOLDS: [(f64, f64); 6] = [(-4.5, 0.5), (-4.0, 0.6), (-3.5, 0.7), (-3.0, 0.8), (-2.5, 0.9), (-2.0, 1.0)];
/// SDE group 182 police hulls by faction. Corporations come from chrFactions.
const FLEETS: [(i64, &[i32]); 8] = [
    (500001, &[9971, 10660, 9970, 9965, 11521]),
    (500002, &[9978, 9977, 9989, 11520]),
    (500003, &[9959, 9962, 9960, 11515]),
    (500004, &[9991, 9983, 9984, 11519]),
    (500006, &[10035, 10036, 11126]),
    (500007, &[10097, 10100, 10099, 11517]),
    (500008, &[9987, 9988, 10674, 11518]),
    (500013, &[94175, 94173, 94174]),
];

pub(super) fn empire(sde: &Sde, system: i64) -> Option<(i64, f64)> {
    let row = sde.map.system(system)?;
    let security = row.security.filter(|value| *value >= HIGH_SECURITY)?;
    let faction = row.faction_id?;
    FLEETS.iter().any(|(id, _)| *id == faction).then_some((faction, security))
}

pub(super) fn wanted(security: f64, character: f64, standing: f64, group: Option<i32>) -> bool {
    group != Some(GROUP_CAPSULE) && security >= HIGH_SECURITY &&
        (standing <= BAD_STANDING || THRESHOLDS.iter().find(|(threshold, _)| character <= *threshold)
            .is_some_and(|(_, minimum)| (security * SECURITY_SCALE).round() / SECURITY_SCALE >= *minimum))
}

pub(super) fn fleet(sde: &Sde, faction: i64) -> Option<(i64, Vec<&TypeData>)> {
    let (_, types) = FLEETS.iter().find(|(id, _)| *id == faction)?;
    let corporation = sde.factions.get(faction)?.corporation_id?;
    let hulls: Vec<_> = types.iter().filter_map(|id| sde.types.get(*id)).filter(|kind| {
        kind.group_id == Some(GROUP_POLICE)
            && kind.attribute(ATTR_STRUCTURE_HP).is_some_and(|value| value.is_finite() && value > 0.0)
            && (ATTR_DAMAGE.iter().any(|id| kind.attribute(*id).is_some_and(|value| value.is_finite() && value > 0.0))
                || kind.attribute(ATTR_ENTITY_MISSILE_TYPE).is_some_and(|value| value > 0.0))
    }).collect();
    (!hulls.is_empty()).then_some((corporation, hulls))
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
