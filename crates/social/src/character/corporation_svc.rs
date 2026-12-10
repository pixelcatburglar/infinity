//! Employment history and persistent medals for `corporationSvc`.
//! Mirrors medals.py and character information using corporation history and medal tables.
//! Character transfers remain empty; medal fees, privacy and notifications use shared services.
use super::*;

/// Employment history: the current corporation since the character was created.
async fn employment<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, id: i64) -> CallResult {
    let history = crate::corps::employment_rows(c.db, id).await?;
    Ok(Value::tuple([Value::List(history), Value::list([])]))
}

pub(super) async fn dispatch<C: TransactionContext<R::Outbox>, R: CharacterRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    let me = char_id(c);
    Some(match (call.service, call.method) {
        ("corporationSvc", "CreateMedal" | "SetMedalStatus" | "GetAllCorpMedals" | "GetRecipientsOfMedal" | "GetMedalDetails" | "GiveMedalToCharacters" | "GetMedalsReceived") => {
            crate::corps::medals::dispatch(c.db, c.session, call, |value, outbox| c.runtime.dispatch(value, outbox)).await
        }
        ("corporationSvc", "GetEmployementRecordAndCharacterTransfers") => {
            let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(me);
            employment(c, id).await
        }
        // Just the history, newest first (facWarSvc.IsCharacterInFwCooldown).
        ("corporationSvc", "GetEmploymentRecord") => {
            let id = call.args.first().and_then(|v| v.as_int()).unwrap_or(me);
            crate::corps::employment_rows(c.db, id).await.map(Value::List)
        }

        _ => return None,
    })
}
