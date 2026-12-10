//! Low-frequency alliance policy preparation against a pinned authored package.
//! Only immutable scalar/claim snapshots enter Lua; locks, jobs and ownership stay Rust-owned.
use infinity_storage::dao::sovereignty::{policy::PolicyRow, systems::SystemRow};
use infinity_service::call::{db_err, CallError};
use mlua::{Table, Value};
use crate::lua::content::{PinnedPolicy, PackageDomain};

impl PinnedPolicy {
    pub(crate) fn prime_bounds(&self) -> Result<(i64, i64), CallError> {
        match &self.package.domain {
            PackageDomain::Sovereignty(values) => values.prime_min_hour.zip(values.prime_max_hour).ok_or_else(|| db_err(anyhow::anyhow!("retained policy has no prime capability"))),
            _ => Err(db_err(anyhow::anyhow!("not a sovereignty policy"))),
        }
    }
    pub(crate) fn initial_prime(&self) -> Result<i64, CallError> {
        match &self.package.domain {
            PackageDomain::Sovereignty(values) => values.initial_prime_hour.ok_or_else(|| db_err(anyhow::anyhow!("retained policy has no prime capability"))),
            _ => Err(db_err(anyhow::anyhow!("not a sovereignty policy"))),
        }
    }

    pub(crate) fn window(&self, prime: i64, adm: f64) -> Result<(i64, i64), CallError> {
        if !adm.is_finite() || adm < 1.0 { return Err(db_err(anyhow::anyhow!("invalid frozen ADM"))); }
        let lua = &self.registry.lua;
        let input = lua.create_table().map_err(db_err)?;
        input.set("prime", prime).map_err(db_err)?;
        input.set("adm", adm).map_err(db_err)?;
        let PackageDomain::Sovereignty(values) = &self.package.domain else { return Err(db_err(anyhow::anyhow!("not a sovereignty policy"))); };
        let source = std::str::from_utf8(&self.package.row.source).map_err(db_err)?;
        let wrapper = format!("local input, policy = ...; local exports = (function()\n{source}\nend)(); return exports.Window(input, policy)");
        let result = super::run_closed(lua, &wrapper, &self.package.config, (input, lua.create_userdata(values.clone()).map_err(db_err)?), None).map_err(db_err)?;
        let Value::Table(result) = result else { return Err(db_err(anyhow::anyhow!("invalid frozen window plan"))); };
        let start: f64 = result.get("start").map_err(db_err)?;
        let finish: f64 = result.get("finish").map_err(db_err)?;
        if !start.is_finite() || !finish.is_finite() || start >= finish || start < i64::MIN as f64 || finish >= i64::MAX as f64 {
            return Err(db_err(anyhow::anyhow!("invalid frozen window bounds")));
        }
        Ok((start.round() as i64, finish.round() as i64))
    }

    /// Evaluate an authored decision outside all database and actor locks.
    pub(crate) fn council(&self, operation: &str, row: &PolicyRow, owned: &[SystemRow], system: Option<i64>, hour: Option<i64>, now: i64) -> Result<PolicyRow, CallError> {
        let lua = &self.registry.lua;
        let input = lua.create_table().map_err(db_err)?;
        let fill = || -> mlua::Result<()> {
            input.set("operation", operation)?; input.set("now", now)?;
            input.set("system", system)?; input.set("hour", hour)?;
            input.set("current", row.current_capital_system)?;
            input.set("appointed", row.last_capital_changed_at)?;
            input.set("lost", row.capital_lost_at)?;
            input.set("not_before", row.capital_change_not_before)?;
            input.set("pending", row.pending_capital_system)?;
            input.set("epoch", row.pending_capital_epoch)?;
            input.set("due", row.pending_effective_at)?;
            input.set("version", row.pending_content_version.as_deref())?;
            input.set("prime", row.current_prime_hour)?;
            input.set("new_prime", row.pending_prime_hour)?;
            input.set("prime_due", row.prime_valid_after)?;
            input.set("prime_version", row.prime_content_version.as_deref())?;
            let claims = lua.create_table()?;
            for claim in owned { claims.set(claim.system_id, claim.ownership_epoch)?; }
            input.set("claims", claims)?;
            input.set("count", owned.len())?;
            input.set("policy_version", self.version())?;
            Ok(())
        };
        fill().map_err(db_err)?;
        let PackageDomain::Sovereignty(values) = &self.package.domain else { return Err(db_err(anyhow::anyhow!("not a sovereignty policy"))); };
        let source = std::str::from_utf8(&self.package.row.source).map_err(db_err)?;
        let wrapper = format!("local input, policy = ...; local exports = (function()\n{source}\nend)(); return exports.Council(input, policy)");
        let output = super::run_closed(lua, &wrapper, &self.package.config, (input, lua.create_userdata(values.clone()).map_err(db_err)?), None).map_err(db_err)?;
        let Value::Table(output) = output else { return Err(db_err(anyhow::anyhow!("invalid alliance policy plan"))); };
        decode(row, &output, now).map_err(db_err)
    }
}

fn decode(previous: &PolicyRow, output: &Table, now: i64) -> mlua::Result<PolicyRow> {
    let mut row = previous.clone();
    let integer = |name: &str| -> mlua::Result<Option<i64>> {
        match output.get::<Value>(name)? {
            Value::Nil => Ok(None),
            Value::Integer(value) => Ok(Some(value)),
            _ => Err(mlua::Error::runtime("alliance policy requires exact integers")),
        }
    };
    row.current_capital_system = integer("current")?;
    row.last_capital_changed_at = integer("appointed")?;
    row.capital_lost_at = integer("lost")?;
    row.capital_change_not_before = integer("not_before")?;
    row.pending_capital_system = integer("pending")?;
    row.pending_capital_epoch = integer("epoch")?;
    row.pending_effective_at = integer("due")?;
    row.pending_content_version = output.get("version")?;
    row.current_prime_hour = integer("prime")?;
    row.pending_prime_hour = integer("new_prime")?;
    row.prime_valid_after = integer("prime_due")?;
    row.prime_content_version = output.get("prime_version")?;
    if row.capital_change_not_before < previous.capital_change_not_before
        || row.current_capital_system.is_some_and(|id| id <= 0)
        || row.pending_capital_system.is_some_and(|id| id <= 0)
        || row.pending_capital_epoch.is_some_and(|epoch| epoch < 0)
        || row.last_capital_changed_at != previous.last_capital_changed_at
            && (row.last_capital_changed_at != Some(now) || row.capital_change_not_before.is_none_or(|due| due <= now))
        || row.capital_lost_at != previous.capital_lost_at
            && (row.capital_lost_at != Some(now) || row.capital_change_not_before.is_none_or(|due| due <= now))
        || row.pending_prime_hour.is_some() != row.prime_valid_after.is_some()
        || row.pending_prime_hour.is_some() != row.prime_content_version.is_some()
        || row.pending_capital_system.is_some() != row.pending_effective_at.is_some()
        || row.pending_capital_system.is_some() != row.pending_capital_epoch.is_some()
        || row.pending_capital_system.is_some() != row.pending_content_version.is_some()
        || row.pending_capital_system.is_some_and(|system| Some(system) == row.current_capital_system)
        || row.pending_effective_at.is_some_and(|due| row.capital_change_not_before.is_some_and(|limit| due < limit)) {
        return Err(mlua::Error::runtime("alliance policy violates durable constraints"));
    }
    Ok(row)
}
