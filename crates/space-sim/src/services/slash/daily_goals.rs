//! Daily-goal QA commands from dailygoals/client/qa.py.
//! Authorization delegates to persisted QA roles, the isolated account allowlist
//! and real online ownership; generic GM or Lua slash admission cannot bypass it.
use infinity_core::{consts::UUID_LEN, messages::gm};
use infinity_service::{call::CallError, identity::Identity};
use crate::services::daily_goals::{admin::closure, Resources};
use infinity_social::daily_goals::Error;
use super::{Client, slash_error};

pub(super) async fn command(c: &mut Client, args: &[String]) -> Result<String, CallError> {
    let regen = matches!(args, [op] if op == "regen");
    let expire = matches!(args, [op, _] if op == "expire");
    if !regen && !expire { return Err(slash_error(gm::GM_DAILY_GOALS_USAGE.into())); }
    let identity = Identity::from_session(&c.session);
    let mut resources = Resources::from_world(&c.world).map_err(error)?;
    resources.config = c.cfg.game.daily_goals.clone();
    let mut request = [0; UUID_LEN];
    for word in request.chunks_exact_mut(std::mem::size_of::<u64>()) { word.copy_from_slice(&crate::handshake::random_u64().to_be_bytes()); }
    let config = &c.cfg.game.daily_goals;
    let at = infinity_core::time::filetime_now();
    if regen {
        closure::regenerate(&resources, &identity, c.login.user_id, &request, config, at).await.map_err(error)?;
        Ok(gm::GM_DAILY_GOALS_REGENERATED.into())
    } else {
        closure::expire(&resources, &identity, c.login.user_id, &request, &args[1], config, at).await.map_err(error)?;
        Ok(gm::GM_DAILY_GOALS_EXPIRED.into())
    }
}

fn error(error: Error) -> CallError {
    match error {
        Error::Internal(error) => error,
        Error::Invalid => slash_error(gm::GM_DAILY_GOALS_USAGE.into()),
        _ => slash_error(gm::GM_DAILY_GOALS_DENIED.into()),
    }
}
