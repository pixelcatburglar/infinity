//! Pure stable-phase evolution kernel for mercenaryden simulation state.
//! Authored stage bounds and periods are compiled at publication; no SQL or Lua.
use infinity_storage::dao::mercenary_dens::Row;
use crate::lua::content::mercenary_dens::{Policy,Stage};
pub(crate) fn stage(policy:&Policy,level:i64)->&Stage {
    // Compilation proves exhaustive ordered bounds over every legal level.
    &policy.stages[policy.stages.partition_point(|s|s.maximum<level)]
}
pub(crate) fn advance(row:&mut Row,to:i64,policy:&Policy) {
    let period=infinity_core::time::filetime_ticks_from_seconds(policy.evolution_seconds);
    if row.evolution_paused_at.is_none() && row.enabled && !row.orphaned && row.reinforced_until.is_none() {
        let development=row.development_remainder+to-row.development_at;
        row.development=(row.development+development/period).min(policy.stages.last().map_or(0,|s|s.maximum));
        row.development_remainder=development%period;
        let anarchy=row.anarchy_remainder+to-row.anarchy_at;
        row.anarchy=(row.anarchy+anarchy/period).min(policy.stages.last().map_or(0,|s|s.maximum));
        row.anarchy_remainder=anarchy%period;
    }
    row.development_at=to;row.anarchy_at=to;
}
