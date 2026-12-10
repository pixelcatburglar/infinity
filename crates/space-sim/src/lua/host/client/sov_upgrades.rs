//! Scoped adapters for the three sovereignty-hub fuel ACL remote calls.
//! Mirrors `sovSvc.py` Get/SetSovHubFuelAccessGroup and the local membership read.
//! Lua receives one captured operation, never editable caller or target data;
//! authorization and persistence live only in the shared fuel service.
use crate::{client::Client, services::sov_upgrades::{fuel, model::Resources}};
use infinity_service::{call::{Call, CallError, CallResult, notify_error, value_positive_id}, identity::Identity};
use marshal::Value;

enum Operation { Get(i64), Set(i64, Option<i64>), IsLocal }
pub(crate) struct Invocation { operation: Operation, identity: Identity, user: i64 }
pub(crate) fn claimed(call: &Call<'_>) -> bool {
    call.service == "sovMgr" && matches!(call.method, "GetSovHubFuelAccessGroup" | "SetSovHubFuelAccessGroup" | "IsOnLocalSovHubFuelAccessGroup")
}
impl Invocation {
    pub(crate) fn capture(client: &Client, call: &Call<'_>) -> Result<Self, CallError> {
        let bad = || notify_error(infinity_core::messages::sov_upgrades::BAD_REQUEST);
        let operation = match (call.method, call.args) {
            ("GetSovHubFuelAccessGroup", [_]) => Operation::Get(value_positive_id(call.args.first()).ok_or_else(bad)?),
            ("SetSovHubFuelAccessGroup", [_, group]) => {
                let system = value_positive_id(call.args.first()).ok_or_else(bad)?;
                let group = if matches!(group, Value::None) { None } else { Some(value_positive_id(Some(group)).ok_or_else(bad)?) };
                Operation::Set(system, group)
            }
            ("IsOnLocalSovHubFuelAccessGroup", []) => Operation::IsLocal,
            _ => return Err(bad()),
        };
        Ok(Self { operation, identity: Identity::from_session(&client.session), user: client.login.user_id })
    }
    pub(super) async fn run(self, client: &Client) -> CallResult {
        let current = Identity::from_session(&client.session);
        if self.user != client.login.user_id || self.identity.char_id != current.char_id || self.identity.corp_id != current.corp_id
            || self.identity.ship_id != current.ship_id || self.identity.system_id != current.system_id || self.identity.station_id != current.station_id {
            return Err(CallError::Internal(anyhow::anyhow!("upgrade invocation identity changed")));
        }
        let resources = Resources { db: client.db.clone(), world: client.world.clone(), sde: client.sde.clone() };
        match self.operation {
            Operation::Get(system) => Ok(fuel::get_access_group(resources, self.identity, system).await?.map(Value::Int).unwrap_or(Value::None)),
            Operation::Set(system, group) => { fuel::set_access_group(resources, self.identity, system, group).await?; Ok(Value::None) }
            Operation::IsLocal => Ok(Value::Bool(fuel::is_on_local_access_group(resources, self.identity).await?)),
        }
    }
}
