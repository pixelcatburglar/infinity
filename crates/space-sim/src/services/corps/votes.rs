//! Runtime voteManager adapter: identity, policy, real transaction and law bridges.
//! Closed reads, ballot admission and proposal rules live in infinity-social.
use super::*;
use infinity_social::corps::{votes as business, vote_request as requests};
fn invalid() -> CallError { notify_error(messages::corporations::VOTE_INVALID) }
fn int_arg(call: &Call<'_>, index: usize) -> Result<i64, CallError> {
    match call.args.get(index) { Some(Value::Int(value)) => Ok(*value), _ => Err(invalid()) }
}

async fn handle(c: &Client, call: &Call<'_>) -> CallResult {
    let actor = c.session.int("charid").unwrap_or(0);
    let db = &c.db;
    match call.method {
        "CanRunForCEO" => {
            if !call.args.is_empty() { return Err(invalid()); }
            let (issuer, _) = membership(db, actor).await?;
            let policy = crate::services::alliances::policy::prepare()?;
            let share_percent = crate::services::alliances::policy::rules(&policy)?.ceo_share_percent;
            Ok(Value::Bool(requests::can_run_for_ceo(db, &c.sde, actor, issuer, filetime_now(), share_percent).await?))
        }
        "ActivateSanctionedAction" => {
            let id = int_arg(call, 0)?;
            sanctions::activate(&infinity_service::identity::Identity::from_session(&c.session), db, &c.world, &c.sde, id).await?;
            Ok(Value::None)
        }
        "InsertVoteCase" => {
            let request = Arc::new(requests::parse(call, actor)?);
            let id = vote_request::create(db, &c.world, &c.sde, actor, request).await?;
            Ok(Value::Int(id))
        }
        "InsertVote" => {
            let issuer = int_arg(call, 0)?;
            let id = int_arg(call, 1)?;
            let option = i32::try_from(int_arg(call, 2)?).map_err(|_| invalid())?;
            db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
                business::cast_admitted(tx, outbox, actor, issuer, id, option, filetime_now).await
            }), |value, outbox| std::future::ready(dispatch_world(value, outbox, &c.world))).await?;
            Ok(Value::None)
        }
        _ => business::read(db, actor, call).await,
    }
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "voteManager" { return None; }
    match call.method {
        "CanRunForCEO" | "ActivateSanctionedAction" | "GetCorpSanctionedActions" | "CanViewVotes" | "GetVoteCasesByCorporation" | "GetVoteCase" | "GetVoteCaseOptions" | "GetVotes" | "InsertVoteCase" | "InsertVote" => Some(handle(c, call).await),
        _ => None,
    }
}
