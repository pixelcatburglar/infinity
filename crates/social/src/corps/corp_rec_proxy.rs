//! corpRecProxy transport-independent RPC handlers.
//! Mirrors corporation/base_corporation.py's nine-position create, eight-position update
//! plus minSP/otherMask kwargs, and header-bearing rows consumed by bco_recruitment.
//! Persistent recruitment/authority/wallet rows are authoritative; labels stay client-side.
use super::*;
use infinity_core::session::Session;
use infinity_storage::dao::corporations::recruitment as dao;
use super::recruitment::{self as rules, invalid};
use infinity_economy::wallets::WalletEvents;

pub async fn dispatch<C,O,D>(db:&C,session:&Session,call:&Call<'_>,dispatch:D)->Option<CallResult>
where C:TransactionContext<O>+Executor,O:Default+Notifications+WalletEvents,D:FnOnce(Value,O)->CallResult+Send {
    if call.service!="corpRecProxy" {return None;}
    if !matches!(call.method,"GetRecruitmentAdsForCorporation"|"GetRecruitmentAdsByCorpID"|"GetRecruitmentAd"|"GetRecruiters"|"SearchCorpAds"|"CreateRecruitmentAd"|"UpdateRecruitmentAd"|"DeleteRecruitmentAd") {return None;}
    Some(handle(db,session,call,dispatch).await)
}
async fn handle<C,O,D>(db:&C,session:&Session,call:&Call<'_>,dispatch:D)->CallResult
where C:TransactionContext<O>+Executor,O:Default+Notifications+WalletEvents,D:FnOnce(Value,O)->CallResult+Send {
    let actor=session.int("charid").ok_or_else(invalid)?;
    let corp=session.int("corpid").ok_or_else(invalid)?;
    let id=|index:usize|call.args.get(index).and_then(Value::as_int).filter(|v|*v>0).ok_or_else(invalid);
    let count=|n|if call.args.len()==n {Ok(())}else{Err(invalid())};
    let now=filetime_now();
    match call.method {
        // bco_recruitment.GetRecruitmentAdsForCorporation copies each header-bearing Row.
        "GetRecruitmentAdsForCorporation"=>{
            count(0)?;
            if !permissions::load(db,actor).await?.is_some_and(|a|a.live&&a.corporation==corp) {return Err(notify_error(messages::recruitment::AUTHORITY));}
            Ok(Value::list(dao::ads(db,corp,None).await.map_err(db_err)?.into_iter().map(rules::row)))
        }
        // corpRecruitmentContainer.PopulateSearchResultsByCorpID wraps these rows itself.
        "GetRecruitmentAdsByCorpID"=>{count(1)?;Ok(Value::list(dao::ads(db,id(0)?,Some(now)).await.map_err(db_err)?.into_iter().map(rules::row)))}
        "GetRecruitmentAd"=>{count(2)?;Ok(dao::ad(db,id(0)?,id(1)?,Some(now)).await.map_err(db_err)?.map(rules::row).unwrap_or(Value::None))}
        "GetRecruiters"=>{count(1)?;let own=membership(db,actor).await?.0;Ok(Value::list(dao::recruiters(db,id(0)?,now,own).await.map_err(db_err)?.into_iter().map(Value::Int)))}
        // base_corporation.GetRecruitementEntryDataList unpacks (grade, advert).
        "SearchCorpAds"=>{
            let filters=rules::search(call)?;
            let mut ads:Vec<_>=dao::search(db,&filters,now).await.map_err(db_err)?.into_iter().map(|a|(rules::grade(&a,&filters),a)).collect();
            ads.sort_by(|a,b|b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
            Ok(Value::list(ads.into_iter().map(|(grade,ad)|Value::tuple([Value::Float(grade),rules::row(ad)]))))
        }
        "CreateRecruitmentAd"|"UpdateRecruitmentAd"=>{
            let input=rules::edit(call)?;
            let key=session.int("corpAccountKey").and_then(|v|i32::try_from(v).ok()).filter(|key|infinity_economy::corpwallet::valid_key(*key)).ok_or_else(||notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED))?;
            rules::mutate(db,corp,actor,key,Some(input),None,dispatch).await
        }
        "DeleteRecruitmentAd"=>{count(1)?;rules::mutate(db,corp,actor,ACCOUNT_CASH,None,Some(id(0)?),dispatch).await}
        _=>unreachable!(),
    }
}
