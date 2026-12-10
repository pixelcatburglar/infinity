//! contractProxy: contracts between characters and corporations (eve/client/script/ui/shared/neocom/contracts).
//!
//! * Item exchange: the issuer's items (and any reward) go into escrow; the acceptor pays the
//!   price and hands over the requested items from their hangar at the start station, where
//!   both sides receive theirs.
//! * Auction: the escrowed items go to the highest bid when the contract expires, or at once
//!   to a bid that meets the buyout (the contract's collateral). Only the highest bid holds
//!   its ISK; an outbid bidder is refunded.
//! * Courier: the acceptor puts up the collateral and gets a plastic wrap at the start
//!   station; delivering the wrap to their hangar at the end station hands the goods to the
//!   issuer there and pays out reward and collateral. A failed courier contract pays the
//!   collateral to the issuer and leaves the goods with the acceptor, where the wrap is.
//!   The singleton wrap's negative quantity encodes its contract volume in hundredths.
//!
//! Escrowed items stay in game.items, located at -contractID. An expired or rejected
//! contract waits for its issuer to delete it and take the escrow back; expired auctions
//! with bids settle on their own. Public listings pay broker fees and deposits at creation;
//! exchanges also pay sales tax then, while auctions pay tax on the winning amount at sale.
//! Private listings pay only the minimum broker fee. Deposits are refunded when taken, not
//! on deletion or later courier completion or failure. Auction tax rate and cap and the paid
//! deposit are persisted; legacy listings default to zero. Corporate payments and refunds use
//! the captured wallet division. Every contract money leg is journaled atomically in exact cents;
//! faction-warfare fee upgrades are unsupported.
//! corporation custody uses authorized office divisions or station Deliveries.
//! Corporation-assigned contracts are available to current members acting personally;
//! corporate courier completion requires current membership and actual package custody.
//! Corporation blueprint locks and pending vote-case reservations freeze originals
//! inside escrow handovers and outright escrow destruction.
//! Contract lifecycle mutations guard the previous persisted status and commit atomically;
//! their notifications are delivered only after commit. Overdue couriers remain in progress
//! until manually failed, and their acceptors may still complete them.
//! GMs can advance outstanding contract deadlines; bid auctions settle through the normal lifecycle.
//! Contract and item state comes from game tables; station ancestry comes from the loaded SDE.
//! Skill-based outstanding caps follow the client; listing page sizes use contracts configuration.
//! Auction settlement scans run as durable periodic jobs registered through the services
//! scheduler and persisted in game.jobs, not detached maintenance sleeps. Scan errors
//! propagate to the scheduler for retry.
//! Escrowed item quantities project to the client display limit; requested quantities
//! keep the issuer's exact long-format numbers.

mod custody;
mod lifecycle;
mod lists;
mod runtime;
use lifecycle::{accept, complete, create, delete_one, place_bid, settle_expired};
use lists::{escrow, items_in, list_for_owner, login_info, page_info, search, split_stack};
use infinity_economy::contracts::{contract, bundles, listing, contract_keyval, STATUS_OUTSTANDING, STATUS_IN_PROGRESS};
use infinity_economy::contracts::lists::{bidding_on, in_progress, needing_attention};
use infinity_storage::dao::contracts::query::{self, Filter};
use infinity_service::call::{db_err, notify_error, user_error, value_id_list, Call, CallError, CallResult};
use infinity_core::{consts::FLAG_HANGAR, messages};
use infinity_economy::market::lock;
use crate::{client::Client, db::Db, space::World};
use infinity_sde::Sde;
use marshal::Value;
use std::{future::Future, sync::Arc};

use infinity_economy::contracts::truthy;
// ---------------------------------------------------------------- lifecycle


/// Execute one scheduler-driven auction settlement scan.
pub(crate) fn settle_auctions(db: Db, world: Arc<World>, _: infinity_storage::jobs::Job) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        settle_expired(&db, world.sde(), &world).await.map_err(infinity_service::call::startup_call_error)
    })
}


pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "contractProxy" {
        return None;
    }
    let int = |i: usize| call.args.get(i).and_then(|v| v.as_int()).unwrap_or(0);
    let for_corp = |i: usize| truthy(call.args.get(i));
    Some(match call.method {
        // eve/client/script/ui/shared/neocom/contracts/contractentry.py:_ExpireContract
        // sends one contractID and ignores the result (None).
        "GM_ExpireContract" => {
            if c.login.role & infinity_core::consts::ROLE_GML == 0 {
                Err(notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION))
            } else if c.session.int("charid").unwrap_or(0) <= 0 {
                Err(notify_error(messages::gm::GM_ARGS_NO_CHARACTER))
            } else if let [Value::Int(id)] = call.args {
                if *id > 0 { lifecycle::gm_expire(c, *id).await }
                else { Err(user_error(messages::MSG_CON_CONTRACT_NOT_FOUND, vec![])) }
            } else {
                Err(user_error(messages::MSG_CON_CONTRACT_NOT_FOUND, vec![]))
            }
        }
        "CreateContract" => match call.args.first() {
            Some(info) => create(c, info).await,
            None => Err(notify_error(messages::CONTRACT_CREATION_REQUEST_MISSING)),
        },
        "GetContract" => match contract(&c.db, int(0)).await {
            Ok(k) => bundles(&c.db, &c.sde, &[k]).await.map(|mut b| b.pop().unwrap_or(Value::None)),
            Err(e) => Err(e),
        },
        "AcceptContract" => accept(c, int(0), for_corp(1)).await,
        "CompleteContract" => complete(c, int(0), int(1) as i32).await,
        "DeleteContract" => {
            let _trading = lock().await;
            delete_one(c, int(0)).await.map(|_| Value::Bool(true))
        }
        // DeleteMultipleContracts([contractID]) -> (deleted, failed)
        "DeleteMultipleContracts" => {
            let ids = value_id_list(call.args.first());
            let _trading = lock().await;
            let (mut deleted, mut failed) = (vec![], vec![]);
            for id in ids {
                match delete_one(c, id).await {
                    Ok(()) => deleted.push(Value::Int(id)),
                    Err(CallError::User { .. }) => failed.push(Value::Int(id)),
                    Err(e) => return Some(Err(e)),
                }
            }
            Ok(Value::tuple([Value::List(deleted), Value::List(failed)]))
        }
        "PlaceBid" => place_bid(c, int(0), call.args.get(1).and_then(|v| v.as_float()).unwrap_or(0.0), for_corp(2)).await,
        // FinishAuction(contractID, isIssuer): expired auctions settle on their own; settle now if due.
        "FinishAuction" => {
            let r = settle_expired(&c.db, &c.sde, &c.world).await;
            r.map(|_| Value::Bool(true))
        }
        "SearchContracts" => search(c, call.kwargs).await,
        "GetContractListForOwner" => list_for_owner(c, call).await,
        "GetMyBids" => match lists::selected_owner(c, for_corp(0)).await {
            Ok(Some(owner)) => match bidding_on(&c.db, owner).await { Ok(list) => listing(&c.db, &c.sde, &list).await, Err(e) => Err(e) },
            Ok(None) => listing(&c.db, &c.sde, &[]).await,
            Err(e) => Err(e),
        },
        "GetMyExpiredContractList" => match lists::selected_owner(c, for_corp(0)).await {
            Ok(Some(owner)) => match needing_attention(&c.db, owner).await { Ok(list) => listing(&c.db, &c.sde, &list).await, Err(e) => Err(e) },
            Ok(None) => listing(&c.db, &c.sde, &[]).await,
            Err(e) => Err(e),
        },
        // GetMyCurrentContractList(isAccepted, forCorp)
        "GetMyCurrentContractList" => {
            let owner = match lists::selected_owner(c, for_corp(1)).await {
                Ok(Some(owner)) => owner,
                Ok(None) => return Some(listing(&c.db, &c.sde, &[]).await),
                Err(e) => return Some(Err(e)),
            };
            let list = if for_corp(0) {
                in_progress(&c.db, owner).await
            } else {
                query::list(&c.db, Filter::Issuer(owner, STATUS_OUTSTANDING)).await.map_err(db_err)
            };
            match list {
                Ok(list) => listing(&c.db, &c.sde, &list).await,
                Err(e) => Err(e),
            }
        }
        "CollectMyPageInfo" => page_info(c).await,
        "NumOutstandingContracts" => lists::counts(c).await,
        "GetLoginInfo" => login_info(c).await,
        "GetMyContractEscrow" => escrow(c).await,
        // GetItemsInDockableLocation(stationID, forCorp)
        "GetItemsInDockableLocation" => items_in(c, int(0), None, for_corp(1), FLAG_HANGAR).await,
        "GetItemsInContainer" => items_in(c, int(0), Some(int(1)), for_corp(2), int(3) as i32).await,
        "GetNumItemsInContainers" => lists::container_counts(c, int(0), &value_id_list(call.args.get(1)), for_corp(2), int(3) as i32).await,
        "SplitStack" => split_stack(c, int(0), int(1), int(2), for_corp(3), int(4) as i32).await,
        // GetCourierContractFromItemID(wrapItemID) -> the contract, or None
        "GetCourierContractFromItemID" => {
            match query::list(&c.db, Filter::Package(int(0), STATUS_IN_PROGRESS)).await.map_err(db_err) {
                Ok(mut list) => Ok(list.pop().map(|k| crate::services::contracts::contract_keyval(&k, &c.sde)).unwrap_or(Value::None)),
                Err(e) => Err(e),
            }
        }
        "DeleteNotification" | "DeleteContractNotification" => Ok(Value::None),
        _ => return None,
    })
}

