//! Calendar manager for `eve/client/script/ui/services/eveCalendarsvc.py`.
//! Uses calendar events/responses and current corporation/alliance authority; automated events are not authored.
use infinity_core::time::{filetime_now};
use super::*;

async fn create<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, call: &Call<'_>, owner: i64) -> CallResult {
    let me = c.session.int("charid").unwrap_or(0);
    let when = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
    let duration = i32::try_from(call.args.get(1).and_then(Value::as_int).unwrap_or(0)).map_err(|_| notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))?;
    let policy = &infinity_config::game().calendar;
    let (title, description) = (value_text(call.args.get(2), usize::try_from(policy.title_max_len).unwrap_or(usize::MAX)), value_text(call.args.get(3), usize::try_from(policy.description_max_len).unwrap_or(usize::MAX)));
    let important = i32::try_from(call.args.get(4).and_then(Value::as_int).unwrap_or(0)).map_err(|_| notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))?;
    if when <= 0 || duration < 0 || title.trim().is_empty() || !matches!(important, 0 | 1) { return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED)); }
    let now = filetime_now();
    let guests: Vec<i64> = call.args.get(5).and_then(|v| v.items()).unwrap_or(&[]).iter().filter_map(|v| v.as_int()).filter(|g| *g != me).take(usize::try_from(policy.max_invitees).unwrap_or(usize::MAX)).collect();
    c.db.transaction(
        |tx, outbox: &mut R::Outbox| {
            let title = title.clone();
            let description = description.clone();
            let guests = guests.clone();
            Box::pin(async move {
                access::lock(tx, me, owner).await?;
                if !access::may_manage(tx, me, owner).await? { return Err(notify_error(messages::PLAYER_CORP_DIRECTOR_REQUIRED_FOR_CORP_EVENT)); }
                let id = dao::create(tx, &dao::NewEvent { owner, creator: me, when, duration, title: &title, description: &description, importance: important, modified: now }).await.map_err(db_err)?;
                if owner == me {
                    dao::initial_responses(tx, id, me, &guests, RESPONSE_UNDECIDED, RESPONSE_ACCEPTED).await.map_err(db_err)?;
                }
                for g in dao::audience(tx, id, RESPONSE_DELETED).await.map_err(db_err)? {
                    if owner != me || g != me {
                        outbox.notify_pilot(g, "OnNewCalendarEvent", vec![Value::Int(id), Value::Int(owner), Value::Int(when), Value::Int(duration as i64), Value::unicode(title.as_str()), Value::Int(important as i64)]);
                    }
                }
                Ok(Value::Int(id))
            })
        },
        |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox)),
    ).await
}
async fn edit<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> CallResult {
    let event = call.args.first().and_then(|v| v.as_int()).unwrap_or(0);
    let me = c.session.int("charid").unwrap_or(0);
    let Some(owner) = dao::owner(c.db, event).await.map_err(db_err)? else { return Err(notify_error(messages::CALENDAR_EVENT_NOT_FOUND)); };
    let old = call.args.get(1).and_then(|v| v.as_int()).unwrap_or(0);
    let when = call.args.get(2).and_then(|v| v.as_int()).unwrap_or(old);
    let duration = i32::try_from(call.args.get(3).and_then(Value::as_int).unwrap_or(0)).map_err(|_| notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))?;
    let policy = &infinity_config::game().calendar;
    let title = value_text(call.args.get(4), usize::try_from(policy.title_max_len).unwrap_or(usize::MAX));
    let important = i32::try_from(call.args.get(6).and_then(Value::as_int).unwrap_or(0)).map_err(|_| notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))?;
    if when <= 0 || duration < 0 || title.trim().is_empty() || !matches!(important, 0 | 1) { return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED)); }
    let description = value_text(call.args.get(5), usize::try_from(policy.description_max_len).unwrap_or(usize::MAX));
    let modified = filetime_now();
    let personal_event = call.method == "EditPersonalEvent";
    let corporation_event = call.method == "EditCorporationEvent";
    let alliance_event = call.method == "EditAllianceEvent";
    c.db.transaction(
        |tx, outbox: &mut R::Outbox| {
            let title = title.clone();
            let description = description.clone();
            Box::pin(async move {
                access::lock(tx, me, owner).await?;
                if !dao::lock_event(tx, event).await.map_err(db_err)? { return Err(notify_error(messages::CALENDAR_EVENT_NOT_FOUND)); }
                let current = dao::owner_date(tx, event).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::CALENDAR_EVENT_NOT_FOUND))?;
                if current.owner_id != owner || current.event_date != old || !access::may_manage(tx, me, owner).await? {
                    return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED));
                }
                let expected_owner = if personal_event { me }
                    else if corporation_event { infinity_service::corporation::membership(tx, me).await?.0 }
                    else { owner };
                if owner != expected_owner || (alliance_event && (owner == me || infinity_service::corporation::is_player_corp(owner))) {
                    return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED));
                }
                dao::edit(tx, &dao::EditEvent { event, when, duration, title: &title, description: &description, importance: important, modified }).await.map_err(db_err)?;
                if old != when { dao::reset_responses(tx, event, RESPONSE_UNDECIDED, RESPONSE_ACCEPTED, RESPONSE_MAYBE).await.map_err(db_err)?; }
                for g in dao::audience(tx, event, RESPONSE_DELETED).await.map_err(db_err)? {
                    outbox.notify_pilot(g, "OnEditCalendarEvent", vec![Value::Int(event), Value::Int(owner), Value::Int(old), Value::Int(when), Value::Int(duration as i64), Value::unicode(title.as_str()), Value::Int(important as i64)]);
                }
                Ok(Value::None)
            })
        },
        |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox)),
    ).await
}

async fn delete<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, event: i64, me: i64) -> CallResult {
    let Some(found) = dao::owner_date(c.db, event).await.map_err(db_err)? else { return Ok(Value::None) };
    let owner = found.owner_id;
    let now = filetime_now();
    c.db.transaction(
        |tx, outbox: &mut R::Outbox| Box::pin(async move {
            access::lock(tx, me, owner).await?;
            access::visible(tx, event, me, None).await?;
            if !dao::lock_event(tx, event).await.map_err(db_err)? { return Ok(Value::None); }
            let current = dao::owner_date(tx, event).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::CALENDAR_EVENT_NOT_FOUND))?;
            if current.owner_id != owner { return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED)); }
            if access::may_manage(tx, me, owner).await? {
                let guests = dao::audience(tx, event, RESPONSE_DELETED).await.map_err(db_err)?;
                dao::delete_event(tx, event, now).await.map_err(db_err)?;
                for guest in guests { outbox.notify_pilot(guest, "OnRemoveCalendarEvent", vec![Value::Int(event), Value::Int(current.event_date), Value::Bool(true)]); }
            } else {
                let details = dao::details(tx, event).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::CALENDAR_EVENT_NOT_FOUND))?;
                if details.owner_id != details.creator_id { return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED)); }
                dao::delete_response(tx, event, me, RESPONSE_DELETED).await.map_err(db_err)?;
                outbox.notify_pilot(me, "OnRemoveCalendarEvent", vec![Value::Int(event), Value::Int(current.event_date), Value::Bool(false)]);
            }
            Ok(Value::None)
        }),
        |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox)),
    ).await
}
pub(super) async fn dispatch<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, call: &Call<'_>) -> Option<CallResult> {
    let me = c.session.int("charid").unwrap_or(0);
    Some(match call.method {
        "CreatePersonalEvent" => create(c, call, me).await,
        "CreateCorporationEvent" => {
            let corp = c.session.int("corpid").unwrap_or(0);
            if !infinity_service::corporation::is_player_corp(corp) { return Some(Err(notify_error(messages::PLAYER_CORP_DIRECTOR_REQUIRED_FOR_CORP_EVENT))); }
            create(c, call, corp).await
        }
        "CreateAllianceEvent" => {
            let alliance = c.session.int("allianceid").unwrap_or(0);
            if alliance <= 0 { return Some(Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))); }
            create(c, call, alliance).await
        }
        "EditPersonalEvent" | "EditCorporationEvent" | "EditAllianceEvent" => edit(c, call).await,
        "DeleteEvent" => {
            let event = infinity_service::call::arg_int(call, 0);
            if let Err(error) = access::visible(c.db, event, me, Some(infinity_service::call::arg_int(call, 1))).await { return Some(Err(error)); }
            delete(c, event, me).await
        }
        "SendEventResponse" => respond(c, call, me).await,
        "GetResponsesForCharacter" => match dao::character_responses(c.db, me).await {
            Ok(rows) => Ok(Value::list(rows.iter().map(|r| keyval([("eventID", Value::Int(r.event_id)), ("status", Value::Int(r.status))])))), Err(e) => Err(db_err(e)),
        },
        "GetResponsesToEvent" => {
            if let Err(error) = access::visible(c.db, infinity_service::call::arg_int(call, 0), me, Some(infinity_service::call::arg_int(call, 1))).await { return Some(Err(error)); }
            dao::event_responses(c.db, infinity_service::call::arg_int(call, 0)).await.map(|rows| Value::list(rows.iter().map(|r| keyval([("characterID", Value::Int(r.char_id)), ("status", Value::Int(r.status))])))).map_err(db_err)
        }
        "UpdateEventParticipants" => {
            let event = infinity_service::call::arg_int(call, 0);
            let owner = match dao::owner(c.db, event).await { Ok(r) => r, Err(e) => return Some(Err(db_err(e))) };
            if owner != Some(me) { return Some(Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))); }
            for g in value_id_list(call.args.get(1)) {
                if let Err(e) = dao::add_response(c.db, event, g, RESPONSE_UNDECIDED).await { return Some(Err(db_err(e))); }
            }
            let gone = value_id_list(call.args.get(2));
            dao::remove_responses(c.db, event, &gone, me).await.map(|_| Value::None).map_err(db_err)
        }
        _ => return None,
    })
}

async fn respond<C: TransactionContext<R::Outbox>, R: CommunicationRuntime>(c: &Context<'_, C, R>, call: &Call<'_>, me: i64) -> CallResult {
    let event = infinity_service::call::arg_int(call, 0);
    let owner = infinity_service::call::arg_int(call, 1);
    let status = i32::try_from(infinity_service::call::arg_int(call, 2)).map_err(|_| notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED))?;
    if !matches!(status, RESPONSE_DECLINED | RESPONSE_ACCEPTED | RESPONSE_MAYBE) { return Err(notify_error(messages::CALENDAR_EVENT_EDIT_NOT_AUTHORIZED)); }
    c.db.transaction(|tx, _outbox: &mut R::Outbox| Box::pin(async move {
        access::lock(tx, me, owner).await?;
        access::visible(tx, event, me, Some(owner)).await?;
        if !dao::lock_event(tx, event).await.map_err(db_err)? { return Err(notify_error(messages::CALENDAR_EVENT_NOT_FOUND)); }
        dao::set_response(tx, event, me, status).await.map_err(db_err)?;
        Ok(Value::None)
    }), |value, outbox| std::future::ready(c.runtime.dispatch(value, outbox))).await
}
