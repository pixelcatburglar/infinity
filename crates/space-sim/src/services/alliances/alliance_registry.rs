//! Public and bound `allianceRegistry` calls, mirroring
//! `eve/client/script/ui/services/alliances`.
//! Shared mechanics in `services::alliances` use the alliance DAO and
//! `game.alliances`, `game.corporations`, `game.alliance_applications` and
//! `game.alliance_history`.
//! Mutual wars are supported separately; the alliance's bills are read and paid
//! by the executor's accountants through services/bills. Sovereignty policy is
//! executed by the authenticated content adapter; social governance stays here.
use infinity_core::time::{filetime_now};
use super::*;
/// A member corporation backs `candidate`; a strict majority of current member
/// corporations elects it, regardless of pilot population.
async fn support_executor(db: &Db, world: &World, me: i64, alliance: i64, candidate: i64) -> Result<(), CallError> {
    let (corp, _) = membership(db, me).await?;
    let policy = policy::prepare()?;
    let rules = *policy::rules(&policy)?;
    db.transaction(
        |tx, outbox: &mut Outbox| Box::pin(async move {
            infinity_social::alliances::alliance_registry::support_executor(tx, outbox, me, corp, alliance, candidate, &rules).await
        }),
        |value, outbox| std::future::ready(dispatch_world(value, outbox, world)),
    ).await
}

async fn delete_member_inner(db: &Db, world: &World, actor: Option<(i64, i64)>, alliance: i64, corp: i64, now: i64, admitted: crate::services::sovereignty::governance::AdmittedAllianceChange, rules: infinity_social::alliances::policy::Policy, closes: bool) -> CallResult {
    let scope = crate::space::combat::law::LawScope {
        characters: Vec::new(), corporations: vec![corp], alliances: vec![alliance], war_owners: vec![corp, alliance],
    };
    let db = db.clone();
    let world = world.shared().ok_or_else(|| infinity_service::call::CallError::Internal(anyhow::anyhow!("world unavailable during alliance member removal")))?;
    // The membership change and its law publication are owned here.
    crate::services::crimewatch::law::owned(async move {
    // The independently owned operation, not the cancellable RPC waiter, owns
    // the economy guard through commit, dispatch and law publication.
    let economic = closes || matches!(&admitted, crate::services::sovereignty::governance::AdmittedAllianceChange::OwnershipChange { .. });
    let _market = if economic { Some(infinity_economy::market::lock().await) } else { None };
    let receipt = crate::services::crimewatch::law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
    let admitted = std::sync::Arc::new(admitted);
    let attempt = receipt.attempt();
    let post = world.clone();
    let written = db.transaction(
        |tx, outbox: &mut Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            let admitted = std::sync::Arc::clone(&admitted);
            Box::pin(async move {
                infinity_social::alliances::alliance_registry::delete_member(tx, outbox, actor, alliance, corp, now, &admitted, &rules, economic, crate::services::sovereignty::stale_error, || attempt.mark_written()).await
            })
        },
        |value, outbox| std::future::ready(dispatch_world(value, outbox, &post)),
    ).await;
    match written {
        Ok(value) => {
            let wars = infinity_storage::dao::wars::by_owners(&db, &[corp, alliance]).await.map_err(db_err)?;
            let intervals: Vec<_> = wars.into_iter().filter(|war| !matches!(war.state, infinity_storage::dao::wars::State::Ended)).map(|war| {
                crate::space::combat::law::WarInterval {
                    war_id: war.war_id, declared_by: war.declared_by, against: war.against,
                    starts_at: war.starts_at, finishes_at: war.finishes_at,
                }
            }).collect();
            receipt.rebind(&world, move |_claim, mut inputs| {
                match &inputs.owner {
                    crate::space::combat::law::OwnerKind::PlayerCorporation { corporation, friendly_fire, .. } if *corporation == corp => {
                        inputs.owner = crate::space::combat::law::OwnerKind::PlayerCorporation { corporation: corp, alliance: None, friendly_fire: *friendly_fire };
                        inputs.wars = intervals.clone();
                    }
                    crate::space::combat::law::OwnerKind::Character { character, corporation, friendly_fire, security, .. } if *corporation == corp => {
                        inputs.owner = crate::space::combat::law::OwnerKind::Character { character: *character, corporation: corp, alliance: None, friendly_fire: *friendly_fire, security: security.clone() };
                        inputs.wars = intervals.clone();
                    }
                    _ => {}
                }
                inputs
            }).await;
            Ok(value)
        }
        Err(error) => { receipt.prove(&db, &world).await; Err(error) }
    }
    }).await
}

async fn delete_member(db: &Db, world: &World, me: i64, alliance: i64, corp: i64) -> CallResult {
    use crate::services::sovereignty::governance::{self, AdmittedAllianceChange};
    let my_corp = membership(db, me).await?.0;
    let policy = policy::prepare()?;
    let rules = *policy::rules(&policy)?;
    loop {
        let members = dao::members(db, alliance).await.map_err(db_err)?;
        let closes = members.len() == 1 && members[0].corporation == corp;
        if infinity_storage::dao::sovereignty::systems::for_corporation(db, corp).await.map_err(db_err)?.is_empty() {
            match delete_member_inner(db, world, Some((me, my_corp)), alliance, corp, filetime_now(), AdmittedAllianceChange::NoOwnershipChange, rules, closes).await {
                Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
                result => return result,
            }
        }
        let db = db.clone();
        let world = world.shared().ok_or_else(|| notify_error(messages::NOT_AUTHORIZED_TO_REMOVE_CORP_FROM_ALLIANCE))?;
        return tokio::spawn(async move {
            loop {
                let now = filetime_now();
                let prepared = match governance::prepare(&db, corp, now).await {
                    Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
                    result => result?,
                };
                let members = dao::members(&db, alliance).await.map_err(db_err)?;
                let closes = members.len() == 1 && members[0].corporation == corp;
                let admitted = governance::admit(&world, prepared, Some(me))?;
                let result = delete_member_inner(&db, &world, Some((me, my_corp)), alliance, corp, now, admitted, rules, closes).await;
                match result {
                    Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
                    result => return result,
                }
            }
        }).await.map_err(db_err)?;
    }
}
/// Resume a durable maintenance closure through the ordinary departure authority.
pub(super) async fn close_overdue(db: &Db, world: &World, alliance: i64) -> Result<(), CallError> {
    use crate::services::sovereignty::governance;
    let policy = policy::prepare()?;
    let rules = *policy::rules(&policy)?;
    loop {
        let members = dao::members(db, alliance).await.map_err(db_err)?;
        let Some(member) = members.first() else { break };
        let closes = members.len() == 1;
        let now = filetime_now();
        let prepared = match governance::prepare(db, member.corporation, now).await {
            Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
            result => result?,
        };
        let admitted = governance::admit(world, prepared, None)?;
        match delete_member_inner(db, world, None, alliance, member.corporation, now, admitted, rules, closes).await {
            Err(error) if crate::services::sovereignty::is_stale(&error) => continue,
            result => { result?; }
        }
    }
    let _market = infinity_economy::market::lock().await;
    db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
        infinity_social::alliances::closure::close_overdue_empty(tx, outbox, alliance).await
    }), |value, outbox| std::future::ready(dispatch_world(value, outbox, world))).await
}

/// allianceRegistry, unbound (public) and bound to the session's alliance.
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let me = c.session.int("charid").unwrap_or(0);
    let (db, world) = (&c.db, &*c.world);
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int()).unwrap_or(0);
    if matches!(call.method, "GetAlliance" | "GetAlliancePublicInfo") {
        let alliance = if call.bound { bound_alliance(c, call).unwrap_or(0) } else { int(0) };
        if alliance > 0 {
            let resources = crate::services::sovereignty::Resources { db: c.db.clone(), sde: c.sde.clone(), world: c.world.clone() };
            if let Err(error) = crate::services::sovereignty::policy::council::advance_if_due(&resources, alliance).await { return Some(Err(error)); }
        }
    }
    if let Some(result) = infinity_social::alliances::alliance_registry::public(db, call).await { return Some(result); }
    // ---- bound to an alliance ----
    let alliance = bound_alliance(c, call)?;
    if let Some(request) = infinity_social::corps::corp_registry::org_social::decode(call) {
        return Some(match request {
            Ok(request) => infinity_social::orgs::execute(db, me, infinity_social::orgs::Owner::Alliance(alliance), request,
                |value, outbox: Outbox| dispatch_world(value, outbox, world)).await,
            Err(error) => Err(error),
        });
    }
    if let Some(result) = infinity_social::alliances::alliance_registry::read(db, me, alliance, call).await { return Some(result); }
    Some(match call.method {
        "GetCapitalSystemInfo" => {
            let valid = call.bound && call.args.is_empty()
                && (matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()))
                && matches!(call.bind_params, Some(Value::Tuple(parts)) if matches!(parts.as_slice(), [Value::Int(id),Value::Int(1)] if *id == alliance));
            match infinity_storage::dao::characters::members::organization(db, me).await {
                Ok(Some(org)) if valid && org.alliance_id == Some(alliance) =>
                    crate::services::sovereignty::queries::read(db, &c.sde, crate::services::sovereignty::queries::Query::CapitalSystemInfo { alliance_id: alliance }).await,
                Ok(_) => Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)),
                Err(error) => Err(db_err(error)),
            }
        }
        "SetCapitalSystem" | "CancelCapitalSystemTransition" | "GetPrimeTimeInfo" | "SetPrimeHour" =>
            Err(notify_error(infinity_core::messages::sovereignty::POLICY_UNAVAILABLE)),
        // UpdateAlliance(description, url)
        "UpdateAlliance" => {
            let corp = match membership(db, me).await { Ok((corp, _)) => corp, Err(error) => return Some(Err(error)) };
            let [Value::Unicode(description), Value::Unicode(url)] = call.args else {
                return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)));
            };
            if description.contains('\0') || url.contains('\0') {
                return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)));
            }
            let (description, url) = (description.clone(), url.clone());
            db.transaction(
                |tx, outbox: &mut Outbox| {
                    let description = description.clone();
                    let url = url.clone();
                    Box::pin(async move {
                        infinity_social::alliances::alliance_registry::update(tx, outbox, me, corp, alliance, &description, &url).await
                    })
                },
                |value, outbox| std::future::ready(dispatch_world(value, outbox, world)),
            ).await
        }
        // {corporationID: application}
        "GetApplications" => {
            let identity = infinity_service::identity::Identity::from_session(&c.session);
            if !call.bound || !matches!(call.bind_params, Some(Value::Tuple(parts)) if parts.len() == 2 && parts[0].as_int() == Some(alliance) && matches!(parts[1], Value::Bool(_))) || !call.args.is_empty() {
                return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)));
            }
            admission::applications(db, &identity, alliance).await
        }
        "UpdateApplication" | "GMForceAcceptApplication" => {
            if !call.bound || !matches!(call.bind_params, Some(Value::Tuple(parts)) if parts.len() == 2 && parts[0].as_int() == Some(alliance) && matches!(parts[1], Value::Bool(_))) {
                return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)));
            }
            let decision = match (call.method, call.args) {
                ("UpdateApplication", [corp, Value::Unicode(text), state]) if corp.as_int().is_some() && state.as_int().and_then(|v| i32::try_from(v).ok()).is_some() && !text.contains('\0') => {
                    (corp.as_int().unwrap(), infinity_social::alliances::admission::Decision::Manager { text: text.clone(), state: i32::try_from(state.as_int().unwrap()).unwrap() })
                }
                ("GMForceAcceptApplication", [corp]) if corp.as_int().is_some() => (corp.as_int().unwrap(), infinity_social::alliances::admission::Decision::Force { role: c.login.role }),
                _ => return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))),
            };
            admission::decide(db, world, &infinity_service::identity::Identity::from_session(&c.session), alliance, decision.0, decision.1).await.map(|_| Value::None)
        }
        "DeclareExecutorSupport" => match call.args {
            [Value::Int(candidate)] if *candidate > 0 => support_executor(db, world, me, alliance, *candidate).await.map(|_| Value::None),
            _ => Err(notify_error(messages::CORP_NOT_ALLIANCE_MEMBER)),
        },
        // DeleteMember(corpID): leave (the corporation's CEO) or remove (executor directors).
        "DeleteMember" => match call.args {
            [Value::Int(corp)] if *corp > 0 => delete_member(db, world, me, alliance, *corp).await,
            _ => Err(notify_error(messages::CORP_NOT_ALLIANCE_MEMBER)),
        },
        // {toID: row(toID, relationship)}
        // SetRelationship(relationship, toID) / DeleteRelationship(toID)
        "SetRelationship" | "DeleteRelationship" => {
            let corp = match membership(db, me).await { Ok((corp, _)) => corp, Err(error) => return Some(Err(error)) };
            let (relationship, to) = match (call.method, call.args) {
                ("SetRelationship", [Value::Int(value), Value::Int(to)]) if *to > 0 && *to != alliance && i32::try_from(*value).is_ok() => (Some(i32::try_from(*value).unwrap()), *to),
                ("DeleteRelationship", [Value::Int(to)]) if *to > 0 && *to != alliance => (None, *to),
                _ => return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))),
            };
            db.transaction(
                |tx, outbox: &mut Outbox| Box::pin(async move {
                    infinity_social::alliances::alliance_registry::relationship(tx, outbox, me, corp, alliance, to, relationship).await
                }),
                |value, outbox| std::future::ready(dispatch_world(value, outbox, world)),
            ).await
        }
        "DeclareWarAgainst" => Err(notify_error(messages::wars::AGGRESSIVE_UNAVAILABLE)),
        // Alliance bills use a client-selected division for manual payment;
        // automatic payment uses the alliance's configured division.
        // PayBill(billID, fromAccountKey): the client's selected division on the
        // current executor corporation's wallet.
        "PayBill" => {
            let key = match call.kwargs.get("fromAccountKey").or_else(|| call.args.get(1))
                .and_then(|value| value.as_int()).and_then(|key| i32::try_from(key).ok()) {
                Some(key) => key,
                None => return Some(Err(notify_error(messages::BILL_PAYMENT_PERMISSION_REQUIRED))),
            };
            let corp = c.session.int("corpid").unwrap_or(0);
            super::super::bills::settlement::pay(db, world, int(0), infinity_economy::bills::settlement::Payer::Alliance { actor: me, alliance, executor: corp, key }).await.map(|_| Value::None)
        }
        _ => return None,
    })
}

#[cfg(all(test, feature = "tests-social"))] mod tests;
