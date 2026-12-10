//! Corporation decoration creation, awards, queries and recipient-owned visibility.
//! Mirrors ui/services/medals.py and shared/medalribbonranks.py using persisted medal
//! templates, graphics, awards and privacy. Fees use shared corporate wallets and the
//! real transaction outbox; no timers or client image assets are owned here.
use infinity_core::{isk::{AmountError, IskAmount, corporation_client_cap}, messages, session::Session, time::filetime_now};
use infinity_economy::{corpwallet, wallets::{self, WalletEvents}};
use infinity_service::{call::{db_err, notify_error, user_error, Call, CallError, CallResult}, corporation, outbox::Notifications, values::{keyval, rowset}};
use infinity_storage::{dao::corporations::{medals as dao, registry}, transaction::TransactionContext, Executor};
use marshal::Value;

/// Client appConst medal name and description bounds.
const NAME_MIN: usize = 3;
const NAME_MAX: usize = 100;
const DESCRIPTION_MIN: usize = 10;
const DESCRIPTION_MAX: usize = 1000;
/// Client medals.GiveMedalToCharacters reason input limit.
const REASON_MAX: usize = 200;
/// Client medalribbonranks.SubmitData part values.
const RIBBON: i64 = 1;
const MEDAL: i64 = 2;
/// Client appConst.medalStatus: deleted, private, public.
const DELETED: i64 = 1;
const PRIVATE: i64 = 2;
const PUBLIC: i64 = 3;
/// Client appConst.refMedalCreation and refMedalIssuing.
const REF_CREATION: i32 = 87;
const REF_ISSUING: i32 = 88;

fn invalid() -> CallError { notify_error(messages::medals::INVALID) }
fn id(value: Option<&Value>) -> Result<i64, CallError> { value.and_then(Value::as_int).filter(|id| *id > 0).ok_or_else(invalid) }
fn confirmation(args: &[Value]) -> Result<bool, CallError> {
    match args.get(3) { None | Some(Value::Bool(false)) => Ok(false), Some(Value::Bool(true)) => Ok(true), _ => Err(invalid()) }
}
fn graphics(values: &[dao::Graphic]) -> Value {
    rowset(&["medalID", "part", "graphic", "color"], values.iter().map(|g| vec![Value::Int(g.medal),Value::Int(g.part),Value::str(&g.graphic),Value::Int(g.color)]).collect())
}
fn received(rows: &[dao::Award]) -> Value {
    rowset(&["medalID","title","description","status","issuerID","date","reason"], rows.iter().map(|a| vec![Value::Int(a.medal),Value::unicode(&a.title),Value::unicode(&a.description),Value::Int(a.status),Value::Int(a.issuer),Value::Int(a.date),Value::unicode(&a.reason)]).collect())
}
async fn read(ex: &(impl Executor + ?Sized), me: i64, method: &str, target: i64) -> CallResult {
    match method {
        "GetAllCorpMedals" => {
            let medals = dao::for_corporation(ex, target).await.map_err(db_err)?;
            let ids: Vec<_> = medals.iter().map(|m| m.id).collect();
            let rows = rowset(&["medalID","title","description","date","creatorID","noRecepients"], medals.iter().map(|m| vec![Value::Int(m.id),Value::unicode(&m.title),Value::unicode(&m.description),Value::Int(m.date),Value::Int(m.creator),Value::Int(m.recipients)]).collect());
            Ok(Value::tuple([rows,graphics(&dao::graphics(ex,&ids).await.map_err(db_err)?)]))
        }
        "GetMedalsReceived" => {
            let awards = dao::awards(ex,None,Some(target),me).await.map_err(db_err)?;
            let mut ids: Vec<_> = awards.iter().map(|a| a.medal).collect(); ids.sort_unstable(); ids.dedup();
            Ok(Value::tuple([received(&awards),graphics(&dao::graphics(ex,&ids).await.map_err(db_err)?)]))
        }
        "GetRecipientsOfMedal" => {
            if dao::details(ex,target).await.map_err(db_err)?.is_none() { return Err(notify_error(messages::medals::NOT_FOUND)); }
            let awards = dao::awards(ex,Some(target),None,me).await.map_err(db_err)?;
            Ok(rowset(&["recepientID","issuerID","date","reason"],awards.iter().map(|a| vec![Value::Int(a.recipient),Value::Int(a.issuer),Value::Int(a.date),Value::unicode(&a.reason)]).collect()))
        }
        "GetMedalDetails" => {
            let m = dao::details(ex,target).await.map_err(db_err)?.ok_or_else(|| notify_error(messages::medals::NOT_FOUND))?;
            let info = rowset(&["medalID","ownerID","numberOfRecipients","title","description"],vec![vec![Value::Int(m.id),Value::Int(m.corporation),Value::Int(m.recipients),Value::unicode(&m.title),Value::unicode(&m.description)]]);
            Ok(keyval(vec![("info",info)]))
        }
        _ => Err(invalid()),
    }
}
#[derive(Clone)]
enum Mutation { Create(String,String,Vec<dao::Graphic>), Award(i64,Vec<i64>,String), Visibility(Vec<(i64,i64)>) }
fn mutation(call: &Call<'_>) -> Result<Mutation,CallError> {
    match call.method {
        "CreateMedal" => {
            if !(3..=4).contains(&call.args.len()) { return Err(invalid()); }
            let title = call.args[0].as_text().ok_or_else(invalid)?.into_owned();
            let description = call.args[1].as_text().ok_or_else(invalid)?.into_owned();
            if !(NAME_MIN..=NAME_MAX).contains(&title.chars().count()) || !(DESCRIPTION_MIN..=DESCRIPTION_MAX).contains(&description.chars().count()) { return Err(invalid()); }
            let values = call.args[2].items().ok_or_else(invalid)?;
            let mut layers = Vec::with_capacity(values.len());
            for value in values {
                let triple = value.items().filter(|t| t.len()==3).ok_or_else(invalid)?;
                let part = triple[0].as_int().filter(|p| matches!(*p,RIBBON|MEDAL)).ok_or_else(invalid)?;
                let graphic = triple[1].as_text().ok_or_else(invalid)?.into_owned();
                let Some((kind,mapping)) = graphic.split_once('.') else { return Err(invalid()); };
                let Some((texture,quadrant)) = mapping.split_once('_') else { return Err(invalid()); };
                if kind.is_empty() || !kind.chars().all(|c| c.is_ascii_alphanumeric()) || texture.parse::<u32>().ok().filter(|n| *n>0).is_none() || quadrant.parse::<u8>().ok().filter(|n| (1..=4).contains(n)).is_none() { return Err(invalid()); }
                let color = triple[2].as_int().filter(|n| *n >= i64::from(i32::MIN) && *n <= i64::from(u32::MAX)).ok_or_else(invalid)?;
                layers.push(dao::Graphic { medal: 0, part, graphic, color });
            }
            if !layers.iter().any(|g| g.part==RIBBON) || !layers.iter().any(|g| g.part==MEDAL) { return Err(invalid()); }
            Ok(Mutation::Create(title,description,layers))
        }
        "GiveMedalToCharacters" => {
            if !(3..=4).contains(&call.args.len()) { return Err(invalid()); }
            let medal = id(call.args.first())?;
            let values = call.args[1].items().ok_or_else(invalid)?;
            let mut recipients: Vec<_> = values.iter().map(|v| id(Some(v))).collect::<Result<_,_>>()?;
            recipients.sort_unstable();
            if recipients.is_empty() || recipients.windows(2).any(|p|p[0]==p[1]) { return Err(notify_error(messages::medals::INVALID_RECIPIENT)); }
            let reason = call.args[2].as_text().ok_or_else(invalid)?.into_owned();
            if reason.trim().is_empty() || reason.chars().count()>REASON_MAX { return Err(invalid()); }
            Ok(Mutation::Award(medal,recipients,reason))
        }
        "SetMedalStatus" => {
            let [Value::Dict(pairs)] = call.args else { return Err(invalid()); };
            let mut changes = Vec::with_capacity(pairs.len());
            for (medal,status) in pairs {
                let status = status.as_int().filter(|s| matches!(*s,DELETED|PRIVATE|PUBLIC)).ok_or_else(invalid)?;
                changes.push((id(Some(medal))?,status));
            }
            changes.sort_unstable_by_key(|p|p.0);
            if changes.windows(2).any(|p|p[0].0==p[1].0) { return Err(invalid()); }
            Ok(Mutation::Visibility(changes))
        }
        _ => Err(invalid()),
    }
}

pub async fn dispatch<C,O,D>(db: &C, session: &Session, call: &Call<'_>, dispatch: D) -> CallResult
where C: TransactionContext<O>, O: Default+Notifications+WalletEvents, D: FnOnce(Value,O)->CallResult+Send {
    let me = session.int("charid").filter(|id| *id>0).ok_or_else(invalid)?;
    if matches!(call.method,"GetAllCorpMedals"|"GetRecipientsOfMedal"|"GetMedalsReceived"|"GetMedalDetails") {
        if call.args.len()!=1 { return Err(invalid()); }
        return read(db,me,call.method,id(call.args.first())?).await;
    }
    let input = mutation(call)?;
    let paid = !matches!(input,Mutation::Visibility(_));
    let confirmed = if paid { confirmation(call.args)? } else { true };
    let key = if paid { session.int("corpAccountKey").and_then(|k|i32::try_from(k).ok()).filter(|k|corpwallet::valid_key(*k)).ok_or_else(||notify_error(messages::medals::DENIED))? } else { 0 };
    let corp = session.int("corpid").unwrap_or(0);
    let fee = match &input {
        Mutation::Create(..) => IskAmount::from_whole_isk(i128::from(infinity_config::game().corporations.medal_creation_fee)),
        Mutation::Award(_,ids,_) => IskAmount::from_whole_isk(i128::from(infinity_config::game().corporations.medal_award_fee)).and_then(|fee|i64::try_from(ids.len()).ok().and_then(|count|fee.checked_mul(count))),
        Mutation::Visibility(_) => Some(IskAmount::ZERO),
    }.ok_or(AmountError)?;
    let _economy = if paid { Some(infinity_economy::market::lock().await) } else { None };
    db.transaction(|tx,outbox:&mut O| {
        let input = input.clone();
        Box::pin(async move {
            if paid {
                let targets = match &input { Mutation::Award(_,ids,_) => ids.as_slice(), _ => &[] };
                let mut locked = targets.to_vec(); locked.push(me); locked.sort_unstable(); locked.dedup();
                if !registry::lock_admission(tx,&[],&[corp],&locked).await.map_err(db_err)? { return Err(notify_error(messages::medals::DENIED)); }
                let authority = corporation::load(tx,me).await?.ok_or_else(||notify_error(messages::medals::DENIED))?;
                if !corporation::allows(&authority,corp,super::ROLE_PERSONNEL_MANAGER) || !corpwallet::can_take(&authority,corp,key) { return Err(notify_error(messages::medals::DENIED)); }
                if let Mutation::Award(medal,ids,_) = &input {
                    if !dao::details(tx,*medal).await.map_err(db_err)?.is_some_and(|m|m.corporation==corp) { return Err(notify_error(messages::medals::NOT_FOUND)); }
                    let members = infinity_storage::dao::characters::members::active_ids(tx,corp).await.map_err(db_err)?;
                    if ids.iter().any(|id| !members.contains(id)) { return Err(notify_error(messages::medals::INVALID_RECIPIENT)); }
                }
                if !confirmed {
                    let key = if matches!(input,Mutation::Create(..)) { messages::MSG_CONFIRM_CREATING_MEDAL } else { messages::MSG_CONFIRM_GIVING_MEDAL };
                    return Err(user_error(key,vec![("cost".into(),Value::Float(fee.client_isk(corporation_client_cap())))]));
                }
                let (entry_type_id, reference_id) = match &input {
                    Mutation::Create(..) => (REF_CREATION, corp),
                    Mutation::Award(medal, ..) => (REF_ISSUING, *medal),
                    Mutation::Visibility(_) => unreachable!(),
                };
                wallets::journal::debit(tx,outbox,wallets::ownership::FinancialOwner { id: corp, wallet_key: key },fee,&infinity_storage::dao::wallets::journal::Entry {
                    actor_id: me, entry_type_id, owner_id1: corp, owner_id2: infinity_core::consts::OWNER_SCC,
                    reference_id, created_at: filetime_now(), description: "Corporation medal fee",
                    market_transaction_id: None, order_id: None, side: 0,
                }).await?;
            }
            let now = filetime_now();
            let changed_medal = match input {
                Mutation::Create(title,description,layers) => {
                    let medal = dao::create(tx,corp,me,&title,&description,now).await.map_err(db_err)?;
                    for (ordinal,g) in layers.iter().enumerate() { dao::insert_graphic(tx,medal,i64::try_from(ordinal).map_err(|_|invalid())?,g).await.map_err(db_err)?; }
                    Some(medal)
                }
                Mutation::Award(medal,ids,reason) => {
                    for recipient in ids { dao::issue(tx,medal,recipient,me,&reason,now).await.map_err(db_err)?; outbox.notify_pilot(recipient,"OnMedalIssued",vec![]); }
                    Some(medal)
                }
                Mutation::Visibility(changes) => {
                    for (medal,status) in &changes { if !dao::set_visibility(tx,*medal,me,*status).await.map_err(db_err)? { return Err(notify_error(messages::medals::NOT_RECEIVED)); } }
                    if !changes.is_empty() { outbox.notify_pilot(me,"OnMedalStatusChanged",vec![]); }
                    None
                }
            };
            if let Some(medal) = changed_medal {
                for member in infinity_storage::dao::characters::members::active_ids(tx,corp).await.map_err(db_err)? { outbox.notify_pilot(member,"OnCorporationMedalAdded",vec![Value::Int(medal)]); }
            }
            Ok(Value::None)
        })
    },|value,outbox|std::future::ready(dispatch(value,outbox))).await
}
