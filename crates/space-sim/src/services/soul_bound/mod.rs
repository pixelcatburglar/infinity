//! Instance soul binding for `soulBound/client/soul_bound_svc.py` and inventory GM calls.
//! Sparse bindings and character preferences live in game tables; unbinding rules
//! are startup SDE data. Permanent type restrictions remain independent. No remote
//! operation can select another character's preference or binding owner.

mod soul_bound;
pub(crate) mod state;
mod unbinding;

use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    soul_bound::dispatch(c, call).await
}
