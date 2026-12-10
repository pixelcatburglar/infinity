//! GM profile grants, parsed by the slash service and committed by social helpers.
//! The client character services observe persisted grants and OnCharacterHandler.
//! Uses character DAOs through the social runtime; selling entitlements is unsupported.
use super::{args, slash_error, Client};
use infinity_core::{consts::GM_ROLES, messages};
use infinity_service::call::CallError;
use infinity_social::character::{recustomization, rename, runtime::Context};

/// Client paperdoll.State.resculpting, the default GM full-editor grant.
const RESCULPTING: i32 = 1;
/// Client paperdoll.State.full_recustomization.
const FULL_RECUSTOMIZATION: i32 = 3;

pub(super) async fn grant_rename(c: &mut Client, argv: &[String]) -> Result<String, CallError> {
    authorize(c)?;
    let target = match argv {
        [] => "me",
        [target] => target.as_str(),
        _ => return Err(slash_error(messages::gm::character_profile::GM_GRANTRENAME_USAGE.into())),
    };
    let target = args::target(c, target).await?;
    let context = Context {
        db: &c.db, sde: &c.sde, session: &c.session, runtime: &*c.world, user_id: c.login.user_id,
    };
    let chances = rename::grant(&context, c.login.role, target).await?;
    Ok(messages::gm::character_profile::gm_grant_rename(target, chances))
}

pub(super) async fn grant_recustomize(c: &mut Client, argv: &[String]) -> Result<String, CallError> {
    authorize(c)?;
    let usage = messages::gm::character_profile::GM_GRANTRECUSTOMIZE_USAGE;
    let (target, state) = match argv {
        [] => ("me", RESCULPTING),
        [target] => (target.as_str(), RESCULPTING),
        [target, state] => {
            let state = state.parse::<i32>().ok().filter(|state| matches!(*state, RESCULPTING | FULL_RECUSTOMIZATION))
                .ok_or_else(|| slash_error(usage.into()))?;
            (target.as_str(), state)
        }
        _ => return Err(slash_error(usage.into())),
    };
    let target = args::target(c, target).await?;
    let context = Context {
        db: &c.db, sde: &c.sde, session: &c.session, runtime: &*c.world, user_id: c.login.user_id,
    };
    recustomization::grant(&context, target, state, c.login.role).await?;
    Ok(messages::gm::character_profile::gm_grant_recustomize(target, state))
}

fn authorize(c: &Client) -> Result<(), CallError> {
    if c.login.role & GM_ROLES == 0 {
        return Err(slash_error(messages::gm::GM_ROLE_REQUIRED.into()));
    }
    Ok(())
}
