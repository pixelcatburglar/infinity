//! Player corporation `corpRegistry` dispatch, mirroring
//! `eve/client/script/ui/services/corporation`.
//! Uses the shared corporation mechanics in `services::corps` and its DAOs,
//! including `game.corporations`, `game.characters`, `game.corp_applications` and startup SDE corporations.
//! Founding uses effective management skill and persists the supplied ISK and LP tax rates.
//! Founding when the closed player-corporation ID range is exhausted is refused without charging.
//! Share ownership and dividends use the corporation ledger; alliance calls have separate handlers.

use super::*;
use infinity_social::corps::corp_registry::FoundInput;
use infinity_social::corps::exit as exit_rules;


pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "corpRegistry" {
        return None;
    }
    // SetAccountKey(accountKey): the wallet division the member acts from.
    if call.method == "SetAccountKey" {
        let key = match infinity_social::corps::corp_registry::inputs::account_key(&c.db, &c.session, call).await {
            Ok(key) => key,
            Err(error) => return Some(Err(error)),
        };
        c.change_session(vec![("corpAccountKey", Value::Int(i64::from(key)))]);
        c.world.set_corp_account_key(c.session.int("charid").unwrap_or(0), c.session.sid, c.session.int("corpid").filter(|id| *id > 0), key);
        return Some(Ok(Value::None));
    }
    let me = c.session.int("charid").unwrap_or(0);
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int());
    let (db, world) = (&c.db, &*c.world);
    let corp = bound_corp(c, call);
    let governance_bound = match call.bind_params {
        Some(p) => p.as_int().or_else(|| p.items().and_then(|t| t.first()?.as_int())).unwrap_or(0),
        None => corp,
    };
    if call.method == "RegisterNewAggressionSettings" {
        return Some(crate::services::crimewatch::aggression::register(c, governance_bound, call).await);
    }
    if let Some(result) = infinity_social::corps::corp_registry::dispatch::dispatch(db, &c.sde, me, corp, governance_bound, call,
        |character| world.online_session(character).map(|session| session.faction_id),
        |value, outbox: Outbox| dispatch_world(value, outbox, world),
        |value, outbox: Outbox| { crate::scheduler::wake(); dispatch_world(value, outbox, world) },
        |issuer, to, quantity, company| shares::transfer(db, world, me, governance_bound, issuer, to, quantity, company),
        |pay_shareholders, amount| dividends::payout(db, world, me, governance_bound, pay_shareholders, amount)).await { return Some(result); }
    Some(match call.method {
        "AddCorporation" => found(c, call).await,
        "CanLeaveCurrentCorporation" => exit_rules::can_leave(db, me, || world.is_online(me)).await,
        "CanBeKickedOut" => {
            let target = int(0).unwrap_or(0);
            exit_rules::can_kick(db, me, target, || world.is_online(target)).await
        }
        "KickOutMember" | "KickOutMembers" => exit_rules::kick_members(call, me, |target| exit::execute(db, &c.sde, world, governance_bound, target, me, None)).await,
        "UpdateApplicationOffer" => update_application(c, call).await,
        "ResignFromCEO" => resign_ceo(db, &c.sde, world, me, governance_bound, int(0)).await,
        _ => return None,
    })
}

/// `AddCorporation(name, ticker, description, url, taxRate, shape1..3, color1..3, typeface,
/// applicationsEnabled, friendlyFire, lpTaxRate)` -> corporationID. Finite founding tax
/// rates clamp to [0,1]; malformed or nonfinite rates are rejected before costs.
/// Later profile edits require the rate to be in range without clamping.
async fn found(c: &Client, call: &Call<'_>) -> CallResult {
    found_core(c, infinity_social::corps::corp_registry::inputs::found(call)?, false).await.map(Value::Int)
}


async fn found_core(c: &Client, input: FoundInput, gm: bool) -> Result<i64, CallError> {
    let (db, world) = (&c.db, &*c.world);
    let sde = c.sde.clone();
    let me = c.session.int("charid").unwrap_or(0);
    let (station, current) = infinity_social::corps::corp_registry::inputs::founding_snapshot(db, &c.session, me, &input).await?;
    let FoundInput { name, ticker, description, url, tax, lp_tax, recruiting, friendly, shapes } = input;
    let db = db.clone();
    let world = world.shared().ok_or_else(|| CallError::Internal(anyhow::anyhow!("world unavailable during corporation founding")))?;
    let scope = crate::space::combat::law::LawScope {
        characters: vec![me], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
    };
    // The market guard, founding transaction and law publication are owned
    // here; a dropped RPC receiver cannot cancel a paid founding.
    super::super::crimewatch::law::owned(async move {
    let _trading = infinity_economy::market::lock().await;
    let receipt = super::super::crimewatch::law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
    let transaction_world = world.clone();
    let attempt = receipt.attempt();
    let post = transaction_world.clone();
    let id = db.transaction(
        |tx, outbox: &mut crate::db::outbox::Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            let (name, ticker, description, url) = (name.clone(), ticker.clone(), description.clone(), url.clone());
            let sde = sde.clone();
            let world = transaction_world.clone();
            Box::pin(async move {
                infinity_social::corps::founding::found_in(tx, &sde, outbox, me, current, station,
                    FoundInput { name, ticker, description, url, tax, lp_tax, recruiting, friendly, shapes },
                    gm, || world.is_online(me), || attempt.mark_written()).await
            })
        },
        |id, outbox| std::future::ready(dispatch_world(id, outbox, &post)),
    ).await;
    let id = match id {
        Ok(id) => {
            let founder = me;
            let intervals = super::super::crimewatch::law::wars_by_subjects(&db, &[founder, id]).await?;
            receipt.rebind(&transaction_world, move |_claim, mut inputs| {
                let rebind = match &inputs.owner {
                    crate::space::combat::law::OwnerKind::Character { character, security, .. } if *character == founder => {
                        Some((*character, security.clone()))
                    }
                    _ => None,
                };
                if let Some((character, security)) = rebind {
                    inputs.owner = crate::space::combat::law::OwnerKind::Character { character, corporation: id, alliance: None, friendly_fire: infinity_storage::dao::corporations::aggression::Settings { enabled: friendly, ..Default::default() }, security };
                    inputs.wars = intervals.clone();
                }
                inputs
            }).await;
            id
        }
        Err(error) => { receipt.prove(&db, &transaction_world).await; return Err(error); }
    };
    info!(target: "infinity_server::services::corps::corp_registry", "corporations: {me} founded {id} [{ticker}] {name}");
    Ok(id)
    }).await
}

/// Found a corporation without the player skill or startup fee requirements.
pub(crate) async fn gm_found(c: &mut Client, name: &str, ticker: &str) -> Result<i64, CallError> {
    found_core(c, FoundInput {
        name: name.trim().to_owned(),
        ticker: ticker.trim().to_uppercase(),
        description: String::new(),
        url: String::new(),
        tax: 0.0,
        lp_tax: 0.0,
        recruiting: true,
        friendly: false,
        shapes: [None; 7],
    }, true).await
}



/// `UpdateApplicationOffer(applicationID, characterID, corporationID, text, status, customMessage, date)`.
async fn update_application(c: &Client, call: &Call<'_>) -> CallResult {
    let (db, world) = (&c.db, &*c.world);
    let sde = c.sde.clone();
    let me = c.session.int("charid").unwrap_or(0);
    let decision = infinity_social::corps::applications::prepare(db, me, call).await?;
    let applicant = decision.applicant;
    let corporation = decision.corporation;
    let joins_corporation = decision.joins_corporation();
    let transaction_world = c.world.clone();
    let scope = crate::space::combat::law::LawScope {
        characters: vec![applicant], corporations: Vec::new(), alliances: Vec::new(), war_owners: Vec::new(),
    };
    let db = db.clone();
    let world = world.shared().ok_or_else(|| CallError::Internal(anyhow::anyhow!("world unavailable during application update")))?;
    // The application decision and its law publication are owned here.
    super::super::crimewatch::law::owned(async move {
    let receipt = super::super::crimewatch::law::acknowledge(&world, crate::space::targeting::next_generation(), &scope).await?;
    let attempt = receipt.attempt();
    let post = world.clone();
    let full = db.transaction(
        |tx, outbox: &mut crate::db::outbox::Outbox| {
            outbox.law_attempt(attempt.clone());
            let attempt = attempt.clone();
            let decision = decision.clone();
            let sde = sde.clone();
            let world = transaction_world.clone();
            Box::pin(async move {
                infinity_social::corps::applications::decide_in(tx, &sde, outbox, me, decision,
                    || world.is_online(applicant), || attempt.mark_written()).await
            })
        },
        |value, outbox| std::future::ready(dispatch_world(value, outbox, &post)),
    ).await;
    match full {
        Ok(true) => { receipt.restore(&world).await; Err(notify_error(messages::corps::CORPORATION_FULL)) }
        Ok(false) if joins_corporation => {
            let corp_row = registry::corporation(&db, corporation).await.map_err(db_err)?.filter(|row| !row.deleted);
            let Some(corp_row) = corp_row else {
                // A missing or deleted player corporation can never prove the
                // joined member's legality: the committed proof seals its
                // record Unavailable rather than publishing a fabricated flag.
                receipt.prove(&db, &world).await;
                return Ok(Value::None);
            };
            let alliance = corp_row.alliance_id;
            let friendly_fire = infinity_storage::dao::corporations::aggression::get(&db, corporation).await.map_err(db_err)?
                .ok_or_else(|| notify_error(messages::aggression::INVALID_CORPORATION))?;
            let mut subjects = vec![applicant, corporation];
            if let Some(alliance) = alliance { subjects.push(alliance); }
            let intervals = super::super::crimewatch::law::wars_by_subjects(&db, &subjects).await?;
            let joined = applicant;
            receipt.rebind(&world, move |_claim, mut inputs| {
                let rebind = match &inputs.owner {
                    crate::space::combat::law::OwnerKind::Character { character, security, .. } if *character == joined => {
                        Some((*character, security.clone()))
                    }
                    _ => None,
                };
                if let Some((character, security)) = rebind {
                    inputs.owner = crate::space::combat::law::OwnerKind::Character { character, corporation, alliance, friendly_fire, security };
                    inputs.wars = intervals.clone();
                }
                inputs
            }).await;
            Ok(Value::None)
        }
        Ok(false) => { receipt.restore(&world).await; Ok(Value::None) }
        Err(error) => { receipt.prove(&db, &world).await; Err(error) }
    }
    }).await
}



/// The corporation a bound corpRegistry is for (its bindParams), else the session's.
fn bound_corp(c: &Client, call: &Call<'_>) -> i64 {
    call.bind_params.and_then(|p| p.as_int().or_else(|| p.items().and_then(|t| t.first()?.as_int()))).unwrap_or(c.session.int("corpid").unwrap_or(0))
}
