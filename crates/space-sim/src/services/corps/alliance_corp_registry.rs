//! Alliance creation and applications through `corpRegistry`, mirroring
//! `eve/client/script/ui/services/alliances` and `eve/client/script/ui/services/corporation`.
//! Closed founding, exact fees and applications are owned by infinity-social over game tables.
//! This adapter retains transport binding, Lua policy pins, World sovereignty admission,
//! owned law acknowledgement/rebind and the original transaction/dispatch/publication order.
use infinity_storage::dao::alliances as dao;
use crate::services::alliances::{self, admission};
use infinity_social::corps::alliance_corp_registry as business;
use infinity_service::call::{db_err, notify_error, trimmed_arg_text, Call, CallError, CallResult}; use infinity_service::values::keyval;
use crate::client::{Client};
use infinity_core::time::filetime_now;
use crate::db::outbox::dispatch_world;
use infinity_core::messages;
use marshal::Value;
use infinity_service::identity::Identity;
use tracing::info;
/// `CreateAlliance(allianceName, shortName, description, url)` on the founder's corpRegistry.
async fn create(c: &Client, call: &Call<'_>) -> CallResult {
    let [Value::Unicode(name), Value::Unicode(short_name), Value::Unicode(description), Value::Unicode(url)] = call.args else {
        return Err(notify_error(messages::ALLIANCE_NAME_LENGTH_INVALID));
    };
    if [name, short_name, description, url].iter().any(|value| value.contains('\0')) {
        return Err(notify_error(messages::ALLIANCE_NAME_LENGTH_INVALID));
    }
    let (name, short_name, description, url) = (name.trim().to_owned(), short_name.trim().to_uppercase(), description.trim().to_owned(), url.trim().to_owned());
    let identity = Identity::from_session(&c.session);
    let corp = bound_corp(call).ok_or_else(|| notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))?;
    if infinity_social::alliances::admission::actor_corp(&c.db, &identity).await? != corp { return Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION)); }
    create_core(c, name, short_name, description, url, false).await.map(Value::Int)
}

async fn create_core(c: &Client, name: String, short_name: String, description: String, url: String, gm: bool) -> Result<i64, CallError> {
    let (db, world) = (&c.db, &*c.world);
    let me = c.session.int("charid").unwrap_or(0);
    let corp = business::unallied_ceo_corp(db, me).await?;
    business::validate_name(db, &name, &short_name).await?;
    let now = filetime_now();
    let policy = alliances::policy::prepare()?;
    let rules = *alliances::policy::rules(&policy)?;
    let prepared = crate::services::sovereignty::governance::prepare(db, corp, now).await?;
    if !matches!(prepared, crate::services::sovereignty::governance::PreparedAllianceChange::NoOwnershipChange) {
        return Err(notify_error(messages::CORP_ALREADY_IN_ALLIANCE));
    }
    let _trading = infinity_economy::market::lock().await;
    let scope = crate::space::combat::law::LawScope {
        characters: Vec::new(), corporations: vec![corp], alliances: Vec::new(), war_owners: vec![corp],
    };
    let db = db.clone();
    let world = world.shared().ok_or_else(|| CallError::Internal(anyhow::anyhow!("world unavailable during alliance founding")))?;
    let identity = Identity::from_session(&c.session);
    // The paid founding and its law publication are owned here.
    super::super::crimewatch::law::owned(async move {
    let receipt = super::super::crimewatch::law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
    let admitted = std::sync::Arc::new(crate::services::sovereignty::governance::admit(&world, prepared, Some(me))?);
    let mut applications: Vec<i64> = dao::applications(&db, dao::ApplicationFilter::Corporation(corp)).await.map_err(db_err)?.into_iter().map(|a| a.alliance).collect();
    applications.sort_unstable(); applications.dedup();
    let attempt = receipt.attempt();
    let post = world.clone();
    let written = db.transaction(
        |tx, outbox: &mut crate::db::outbox::Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            let (name, short_name, description, url) = (name.clone(), short_name.clone(), description.clone(), url.clone());
            let applications = applications.clone();
            let identity = identity;
            let admitted = std::sync::Arc::clone(&admitted);
            Box::pin(async move {
                business::found(tx, outbox, &identity, corp, &applications, &name, &short_name, &description, &url, gm, &rules, &admitted, || attempt.mark_written()).await
            })
        },
        |id, outbox| std::future::ready(dispatch_world(id, outbox, &post)),
    ).await;
    let id = match written {
        Ok(id) => {
            let wars = infinity_storage::dao::wars::by_owners(&db, &[corp, id]).await.map_err(db_err)?;
            let intervals: Vec<_> = wars.into_iter().filter(|war| !matches!(war.state, infinity_storage::dao::wars::State::Ended)).map(|war| {
                crate::space::combat::law::WarInterval {
                    war_id: war.war_id, declared_by: war.declared_by, against: war.against,
                    starts_at: war.starts_at, finishes_at: war.finishes_at,
                }
            }).collect();
            let created = id;
            receipt.rebind(&world, move |_claim, mut inputs| {
                match &inputs.owner {
                    crate::space::combat::law::OwnerKind::PlayerCorporation { corporation, friendly_fire, .. } if *corporation == corp => {
                        inputs.owner = crate::space::combat::law::OwnerKind::PlayerCorporation { corporation: corp, alliance: Some(created), friendly_fire: *friendly_fire };
                        inputs.wars = intervals.clone();
                    }
                    crate::space::combat::law::OwnerKind::Character { character, corporation, friendly_fire, security, .. } if *corporation == corp => {
                        inputs.owner = crate::space::combat::law::OwnerKind::Character { character: *character, corporation: corp, alliance: Some(created), friendly_fire: *friendly_fire, security: security.clone() };
                        inputs.wars = intervals.clone();
                    }
                    _ => {}
                }
                inputs
            }).await;
            id
        }
        Err(error) => { receipt.prove(&db, &world).await; return Err(error); }
    };
    info!(target: "infinity_server::services::corps::alliance_corp_registry", "alliances: {me} of {corp} founded {id} <{short_name}> {name}");
    Ok(id)
    }).await
}

/// Found an alliance without charging the corporation creation fee.
pub(crate) async fn gm_create(c: &mut Client, name: &str, ticker: &str) -> Result<i64, CallError> {
    create_core(c, name.trim().to_owned(), ticker.trim().to_uppercase(), String::new(), String::new(), true).await
}

/// Admit the caller's corporation without an application or executor approval.
pub(crate) async fn gm_join(c: &mut Client, alliance: i64) -> Result<(), CallError> {
    let identity = Identity::from_session(&c.session);
    let corp = infinity_social::alliances::admission::actor_corp(&c.db, &identity).await?;
    admission::decide(&c.db, &c.world, &identity, alliance, corp, infinity_social::alliances::admission::Decision::Join).await
}
/// GetSuggestedAllianceShortNames(name) -> [KeyVal(shortName)]
fn suggested_short_names(name: &str) -> Value {
    Value::list(infinity_social::alliances::suggested_names(name).into_iter().map(|t| keyval([("shortName", Value::unicode(t))])))
}
fn bound_corp(call: &Call<'_>) -> Option<i64> {
    if !call.bound { return None; }
    call.bind_params.and_then(|v| v.as_int().or_else(|| v.items().and_then(|v| v.first()?.as_int())))
}

async fn application_write(c: &Client, corp: i64, alliance: i64, text: Option<String>) -> CallResult {
    let identity = Identity::from_session(&c.session);
    let db = &c.db;
    let now = filetime_now();
    db.transaction(|tx, outbox| {
        let text = text.clone();
        let identity = identity;
        Box::pin(async move {
            business::application_write(tx, outbox, &identity, corp, alliance, text, now).await
        })
    }, |value, outbox| std::future::ready(dispatch_world(value, outbox, &c.world))).await
}
/// The alliance side of corpRegistry.
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let db = &c.db;
    Some(match call.method {
        "CreateAlliance" => create(c, call).await,
        "GetSuggestedAllianceShortNames" => Ok(suggested_short_names(&trimmed_arg_text(call, 0))),
        // ApplyToJoinAlliance(allianceID, applicationText)
        "ApplyToJoinAlliance" => {
            let [alliance, Value::Unicode(text)] = call.args else { return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))); };
            let Some(alliance) = alliance.as_int() else { return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))); };
            let Some(corp) = bound_corp(call) else { return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))); };
            if text.contains('\0') { return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))); }
            application_write(c, corp, alliance, Some(text.clone())).await
        }
        // {allianceID: application} of the session's corporation.
        "GetAllianceApplications" => {
            let Some(corp) = bound_corp(call) else { return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))); };
            if !call.args.is_empty() { return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))); }
            let identity = Identity::from_session(&c.session);
            db.transaction(|tx, _: &mut ()| {
                let identity = identity;
                Box::pin(async move {
                    business::applications(tx, &identity, corp).await
                })
            }, |value, ()| std::future::ready(Ok(value))).await
        }
        "DeleteAllianceApplication" => {
            let [alliance] = call.args else { return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))); };
            let Some(alliance) = alliance.as_int() else { return Some(Err(notify_error(messages::ALLIANCE_APPLICATION_STATUS_INVALID))); };
            let Some(corp) = bound_corp(call) else { return Some(Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))); };
            application_write(c, corp, alliance, None).await
        }
        _ => return None,
    })
}
