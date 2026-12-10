//! Recruitment editor validation and persistent mutations for corpRecProxy.
//! Mirrors base_corporation.CreateRecruitmentAd/UpdateRecruitmentAd and recruitment UI.
//! Uses game recruitment rows, current authority and the shared corporate wallet/outbox.
//! Expiry is evaluated on reads; there is no expiry worker or server-side label catalogue.
use super::*;
use infinity_core::{consts::FILETIME_DAY, messages::recruitment as text};
use infinity_storage::dao::corporations::recruitment as dao;
use infinity_economy::wallets::WalletEvents;
mod inputs;
pub(super) use inputs::{edit, search};
/// Client appConst corporationMaxRecruitmentAds.
const MAX_ADS:i64=3;
/// Client appConst corporationMaxRecruitmentAdDuration (days).
const MAX_DAYS:i64=28;
/// Client appConst.refCorporationAdvertisementFee.
const REF_ADVERTISEMENT: i32 = 86;

#[derive(Clone)]
pub(super) struct Edit { pub id:Option<i64>,pub days:i64,pub title:String,pub description:String,pub types:i64,pub languages:Option<i64>,pub other:i64,pub hours:i64,pub sp:i64,pub recruiters:Vec<i64> }
pub(super) fn invalid()->CallError { notify_error(text::INVALID) }
pub(super) fn row(a:dao::Ad)->Value {
    infinity_service::values::row(Value::list(["adID","corporationID","allianceID","channelID","title","description","typeMask","langMask","otherMask","hourMask1","minSP","memberCount","createDateTime","expiryDateTime"].into_iter().map(Value::str)),vec![Value::Int(a.id),Value::Int(a.corporation),a.alliance.map(Value::Int).unwrap_or(Value::None),Value::None,Value::unicode(a.title),Value::unicode(a.description),Value::Int(a.types),a.languages.map(Value::Int).unwrap_or(Value::None),Value::Int(a.other),Value::Int(a.hours),Value::Int(a.sp),Value::Int(a.members),Value::Int(a.created),Value::Int(a.expires)])
}
/// Server policy: equal-weight mean of requested-bit overlap in each nonempty dimension.
/// A no-preference search matches 100%; this is not a claimed retail ranking formula.
pub(super) fn grade(a:&dao::Ad,f:&dao::Search)->f64 {
    let mut sum=0.0; let mut dimensions=0;
    for (have,want) in [(a.types,f.types),(a.languages.unwrap_or(0),f.languages.unwrap_or(0)),(a.hours,f.hours),(a.other,f.other)] {
        if want!=0 { sum+=f64::from((have & want).count_ones())/f64::from(want.count_ones()); dimensions+=1; }
    }
    if dimensions==0 {100.0} else {sum/f64::from(dimensions)*100.0}
}
pub async fn changed(ex:&(impl Executor + ?Sized),outbox:&mut impl Notifications,corp:i64)->Result<(),CallError>{
    for member in infinity_storage::dao::characters::members::active_ids(ex,corp).await.map_err(db_err)? { outbox.notify_pilot(member,"OnCorporationRecruitmentAdChanged",vec![]); }
    Ok(())
}
/// Call inside the membership transition transaction after the guarded membership write.
pub async fn remove_departed_recruiter(ex:&(impl Executor + ?Sized),outbox:&mut impl Notifications,corp:i64,character:i64)->Result<(),CallError>{
    if dao::remove_departed_recruiter(ex,corp,character).await.map_err(db_err)? { changed(ex,outbox,corp).await?; }
    Ok(())
}
pub(super) async fn mutate<C,O,D>(db:&C,corp:i64,actor:i64,key:i32,input:Option<Edit>,delete:Option<i64>,dispatch:D)->CallResult
where C:TransactionContext<O>,O:Default+Notifications+WalletEvents,D:FnOnce(Value,O)->CallResult+Send {
    let _economy=if input.as_ref().is_some_and(|i|i.id.is_none()||i.days>0) {Some(infinity_economy::market::lock().await)} else {None};
    db.transaction(|tx,outbox:&mut O| {
        let input=input.clone();
        Box::pin(async move {
            if !is_player_corp(corp)||!registry::lock_admission(tx,&[],&[corp],&[actor]).await.map_err(db_err)? {return Err(notify_error(text::AUTHORITY));}
            let authority=permissions::load(tx,actor).await?.ok_or_else(||notify_error(text::AUTHORITY))?;
            if !permissions::allows(&authority,corp,ROLE_PERSONNEL_MANAGER) {return Err(notify_error(text::AUTHORITY));}
            let now=filetime_now();
            if let Some(id)=delete {
                if !dao::delete(tx,corp,id).await.map_err(db_err)? {return Err(notify_error(text::MISSING));}
            } else if let Some(i)=input {
                let old=if let Some(id)=i.id {Some(dao::ad(tx,corp,id,None).await.map_err(db_err)?.ok_or_else(||notify_error(text::MISSING))?)} else {None};
                let base=old.as_ref().map(|a|a.expires.max(now)).unwrap_or(now);
                let remaining=(base-now)/FILETIME_DAY;
                if i.days>MAX_DAYS-remaining {return Err(invalid());}
                let expires=if i.days==0 {old.as_ref().ok_or_else(invalid)?.expires} else {base+i.days*FILETIME_DAY};
                let config=&infinity_config::game().corporations;
                let fee=i128::from(i.days)*i128::from(config.recruitment_ad_daily_fee_isk)+if old.is_none(){i128::from(config.recruitment_ad_base_fee_isk)}else{0};
                if fee>0 {
                    if !infinity_economy::corpwallet::can_take(&authority,corp,key) {return Err(notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED));}
                    infinity_economy::wallets::journal::debit(tx,outbox,infinity_economy::wallets::ownership::FinancialOwner { id: corp, wallet_key: key },infinity_core::isk::IskAmount::from_whole_isk(fee).ok_or(infinity_core::isk::AmountError)?,&infinity_storage::dao::wallets::journal::Entry {
                        actor_id: actor, entry_type_id: REF_ADVERTISEMENT, owner_id1: corp, owner_id2: infinity_core::consts::OWNER_SCC,
                        reference_id: i.id.unwrap_or(corp), created_at: now, description: "Corporation recruitment advertisement",
                        market_transaction_id: None, order_id: None, side: 0,
                    }).await?;
                }
                let data=dao::Input{title:&i.title,description:&i.description,types:i.types,languages:i.languages,other:i.other,hours:i.hours,sp:i.sp};
                let id=if let Some(id)=i.id {if !dao::update(tx,corp,id,&data,expires).await.map_err(db_err)? {return Err(notify_error(text::MISSING));} id}
                    else {dao::create(tx,corp,actor,&data,now,expires,MAX_ADS).await.map_err(db_err)?.ok_or_else(||notify_error(text::LIMIT))?};
                if !dao::replace_recruiters(tx,corp,id,&i.recruiters).await.map_err(db_err)? {return Err(notify_error(text::RECRUITERS));}
            }
            changed(tx,outbox,corp).await?;
            Ok(Value::None)
        })
    },|v,o|std::future::ready(dispatch(v,o))).await
}
