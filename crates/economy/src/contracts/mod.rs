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
//! the captured wallet division. Wallet journals are atomic with every money leg; faction-warfare fee upgrades are unsupported;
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

pub mod custody;
pub mod fees;
mod money;
pub mod ownership;
pub mod lifecycle;
pub mod lists;
pub mod runtime;
use runtime::{Context, ContractRuntime};
use infinity_storage::{Executor, transaction::TransactionContext, dao::{contracts::{Contract, query::{self, Filter}, shared}, items::{loading::ItemQuery, transfers}}};
use infinity_service::{call::{db_err, notify_error, user_error, value_text, Call, CallError, CallResult}, values::keyval, items::{load_items, cap_client_quantity}, corporation};
use crate::market::{lock, station};
use infinity_core::{consts::{ACCOUNT_CASH, FILETIME_DAY, FILETIME_MINUTE, FLAG_HANGAR, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD, TYPE_PLASTIC_WRAP}, messages};
use infinity_sde::Sde;
use marshal::{DbRowDescriptor, DbType, Value};
use std::{collections::HashMap, sync::Arc};
use tracing::info;
// appConst.conType*
pub const TYPE_ITEM_EXCHANGE: i32 = 1;
pub const TYPE_AUCTION: i32 = 2;
pub const TYPE_COURIER: i32 = 3;
/// `eve/common/script/util/contractscommon.py:36`, checked by `createContractWnd.py:1371-1372`.
pub const MAX_COURIER_VOLUME: f64 = 1_200_000.0;
// contractscommon.CONTYPE_*
pub const CONTYPE_AUCTION_AND_ITEM_EXCHANGE: i64 = 10;
pub const CONTYPE_ALL: i64 = 11;

// appConst.conStatus*
pub const STATUS_OUTSTANDING: i32 = 0;
pub const STATUS_IN_PROGRESS: i32 = 1;
pub const STATUS_FINISHED: i32 = 4;
pub const STATUS_REJECTED: i32 = 6;
pub const STATUS_FAILED: i32 = 7;
pub const STATUS_DELETED: i32 = 8;

// appConst.conAvail*
pub const AVAIL_PUBLIC: i64 = 0;
pub const AVAIL_MYSELF: i64 = 1;
pub const AVAIL_MY_CORP: i64 = 2;

pub const SKILL_CONTRACTING: i32 = 25235;
pub const SKILL_ADVANCED_CONTRACTING: i32 = 73912;
/// contractscommon.NUM_CONTRACTS_BY_SKILL and NUM_CONTRACTS_BY_ADVSKILL.
pub const NUM_CONTRACTS_BY_SKILL: [i64; 6] = [1, 5, 9, 13, 17, 21];
pub const NUM_CONTRACTS_BY_ADVSKILL: [i64; 6] = [0, 4, 8, 12, 16, 20];
/// contractscommon.NUM_CONTRACTS_BY_SKILL_CORP and MAX_NUM_CONTRACTS.
pub const NUM_CONTRACTS_BY_SKILL_CORP: [i64; 6] = [10, 20, 30, 40, 50, 60];
pub const MAX_INTERNAL_CONTRACTS: i64 = 500;
/// inventorycommon.const.typeCorporationContracting.
pub const SKILL_CORPORATION_CONTRACTING: i32 = 25233;

/// Attribute of a client object: an old-style instance, a new-style one (contracts.ContractStruct
/// pickles as a NewObj with its __dict__ as state), or a dict.
pub fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    let found = match v {
        Value::Instance(_, state) => state.get(name),
        Value::Reduce { data, dict, .. } | Value::NewObj { data, dict, .. } => data
            .items()
            .and_then(|parts| parts.iter().find_map(|p| p.get(name)))
            .or_else(|| dict.iter().find(|(k, _)| k.as_text().is_some_and(|t| t == name)).map(|(_, v)| v)),
        _ => v.get(name),
    };
    found.filter(|v| !v.is_none())
}

pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(v) => v.as_int().is_some_and(|i| i != 0),
        None => false,
    }
}

/// typeIDs from a list, tuple, set or the keys of a dict.
fn id_list(v: &Value) -> Vec<i32> {
    match v {
        Value::Dict(pairs) => pairs.iter().filter_map(|(k, _)| k.as_int()).map(|i| i as i32).collect(),
        _ => v.items().unwrap_or(&[]).iter().filter_map(|i| i.as_int()).map(|i| i as i32).collect(),
    }
}


pub fn expired(contract: &Contract, now: i64) -> bool {
    contract.expires <= now
}

fn overdue(contract: &Contract, now: i64) -> bool {
    contract.status == STATUS_IN_PROGRESS && contract.accepted.saturating_add(i64::from(contract.num_days).saturating_mul(FILETIME_DAY)) <= now
}

/// May `char_id` (of `corp_id`) take this contract?
async fn available_to(contract: &Contract, ex: &(impl Executor + ?Sized), char_id: i64, corp_id: i64) -> Result<bool, CallError> {
    Ok(contract.assignee == 0 || contract.assignee == char_id
        || (contract.assignee == corp_id && corporation::membership(ex, char_id).await?.0 == corp_id))
}

pub fn contract_keyval(contract: &Contract, sde: &Sde) -> Value {
    let int = Value::Int;
    let start = sde.map.station(contract.start);
    let end = sde.map.station(contract.end);
    keyval([
        ("contractID", int(contract.id)),
        ("type", int(contract.kind as i64)),
        ("issuerID", int(contract.issuer)),
        ("issuerCorpID", int(contract.issuer_corp)),
        ("issuerAllianceID", Value::None),
        ("issuerWalletKey", int(contract.issuer_wallet_key as i64)),
        ("forCorp", Value::Bool(contract.for_corp)),
        ("availability", int(if contract.assignee == 0 { AVAIL_PUBLIC } else if corporation::is_player_corp(contract.assignee) { AVAIL_MY_CORP } else { AVAIL_MYSELF })),
        ("assigneeID", int(contract.assignee)),
        ("acceptorID", int(contract.acceptor)),
        ("acceptorWalletKey", int(contract.acceptor_wallet_key as i64)),
        ("dateIssued", int(contract.issued)),
        ("dateExpired", int(contract.expires)),
        ("dateAccepted", int(contract.accepted)),
        ("dateCompleted", int(contract.completed)),
        ("numDays", int(contract.num_days as i64)),
        ("expires", int(contract.accepted.saturating_add(i64::from(contract.num_days).saturating_mul(FILETIME_DAY)))),
        ("startStationID", int(contract.start)),
        ("startSolarSystemID", int(start.and_then(|s| s.solar_system_id).unwrap_or(0))),
        ("startRegionID", int(start.and_then(|s| s.region_id).unwrap_or(0))),
        ("endStationID", int(contract.end)),
        ("endSolarSystemID", int(end.and_then(|s| s.solar_system_id).unwrap_or(0))),
        ("endRegionID", int(end.and_then(|s| s.region_id).unwrap_or(0))),
        ("price", Value::Float(infinity_core::isk::IskAmount::client_cents(contract.price, infinity_core::isk::personal_client_cap()))),
        ("reward", Value::Float(infinity_core::isk::IskAmount::client_cents(contract.reward, infinity_core::isk::personal_client_cap()))),
        ("collateral", Value::Float(infinity_core::isk::IskAmount::client_cents(contract.collateral, infinity_core::isk::personal_client_cap()))),
        ("title", Value::unicode(contract.title.as_str())),
        ("description", Value::unicode(contract.description.as_str())),
        ("status", int(contract.status as i64)),
        ("volume", Value::Float(contract.volume)),
        ("crateID", int(0)),
    ])
}


pub async fn contract(db: &(impl Executor + ?Sized), id: i64) -> Result<Contract, CallError> {
    query::list(db, Filter::Id(id)).await.map_err(db_err)?.pop().ok_or_else(|| user_error(messages::MSG_CON_CONTRACT_NOT_FOUND, vec![]))
}

async fn set_status(db: &(impl Executor + ?Sized), k: &mut Contract, status: i32, completed: i64) -> Result<(), CallError> {
    if !shared::set_status(db, k.id, k.status, status, completed, k.acceptor, k.acceptor_wallet_key).await.map_err(db_err)? {
        return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
    }
    k.status = status;
    k.completed = completed;
    Ok(())
}

/// contractID -> the contract's item KeyVals.
async fn items_of(db: &(impl Executor + ?Sized), ids: &[i64]) -> Result<HashMap<i64, Vec<Value>>, CallError> {
    let rows = shared::items(db, ids).await.map_err(db_err)?;
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    for r in &rows {
        let contract_id = r.contract_id;
        out.entry(contract_id).or_default().push(keyval([
            ("contractID", Value::Int(contract_id)),
            ("itemID", Value::Int(r.item_id.unwrap_or(0))),
            ("itemTypeID", Value::Int(r.type_id)),
            ("quantity", Value::Int(if r.in_crate { cap_client_quantity(r.quantity) } else { r.quantity })),
            ("inCrate", Value::Bool(r.in_crate)),
            ("parentID", Value::Int(0)),
            ("productivityLevel", Value::None),
            ("materialLevel", Value::None),
            ("copy", Value::Int(0)),
            ("licensedProductionRunsRemaining", Value::None),
            ("damage", Value::Float(0.0)),
            ("flagID", Value::Int(FLAG_HANGAR as i64)),
        ]));
    }
    Ok(out)
}

/// contractID -> bid KeyVals, highest first.
async fn bids_of(db: &(impl Executor + ?Sized), ids: &[i64]) -> Result<HashMap<i64, Vec<Value>>, CallError> {
    let rows = shared::bids(db, ids).await.map_err(db_err)?;
    let mut out: HashMap<i64, Vec<Value>> = HashMap::new();
    for r in &rows {
        let contract_id = r.contract_id;
        out.entry(contract_id).or_default().push(keyval([
            ("bidID", Value::Int(r.bid_id)),
            ("contractID", Value::Int(contract_id)),
            ("bidderID", Value::Int(r.bidder_id)),
            ("amount", Value::Float(infinity_core::isk::IskAmount::client_cents(r.amount, infinity_core::isk::personal_client_cap()))),
            ("dateBid", Value::Int(r.date)),
        ]));
    }
    Ok(out)
}

/// `KeyVal(contract, items, bids)` per contract (GetContract, SearchContracts).
pub async fn bundles(db: &(impl Executor + ?Sized), sde: &Sde, list: &[Contract]) -> Result<Vec<Value>, CallError> {
    let ids: Vec<i64> = list.iter().map(|k| k.id).collect();
    let (mut items, mut bids) = (items_of(db, &ids).await?, bids_of(db, &ids).await?);
    Ok(list
        .iter()
        .map(|k| {
            keyval([
                ("contract", crate::contracts::contract_keyval(&k, sde)),
                ("items", Value::List(items.remove(&k.id).unwrap_or_default())),
                ("bids", Value::List(bids.remove(&k.id).unwrap_or_default())),
            ])
        })
        .collect())
}

/// `KeyVal(contracts, items={contractID: items})` (the my-contracts lists).
pub async fn listing(db: &(impl Executor + ?Sized), sde: &Sde, list: &[Contract]) -> CallResult {
    let ids: Vec<i64> = list.iter().map(|k| k.id).collect();
    let items = items_of(db, &ids).await?;
    Ok(keyval([
        ("contracts", Value::list(list.iter().map(|k| crate::contracts::contract_keyval(&k, sde)))),
        ("items", Value::Dict(items.into_iter().map(|(id, v)| (Value::Int(id), Value::List(v))).collect())),
    ]))
}




async fn escrowed_ids(db: &(impl Executor + ?Sized), contract_id: i64) -> Result<Vec<i64>, CallError> {
    shared::escrowed_ids(db, contract_id).await.map_err(db_err)
}


/// Lose the escrowed items (a courier package that no longer exists).
async fn destroy_escrow<R: ContractRuntime>(db: &(impl Executor + ?Sized), sde: &Sde, contract_id: i64) -> Result<(), CallError> {
    let ids = escrowed_ids(db, contract_id).await?;
    let closure = shared::escrow_closure(db, &ids).await.map_err(db_err)?;
    let captured = infinity_storage::dao::items::parent_locks::capture(db, &closure).await.map_err(db_err)?;
    let requests: Vec<_> = closure.iter().map(|&item_id| infinity_storage::dao::items::parent_locks::LockRequest {
        item_id, strength: infinity_storage::dao::items::parent_locks::LockStrength::Update,
    }).collect();
    let locks = R::lock_items(db, sde, &requests, &[]).await?;
    if captured.len() != closure.len() || captured.iter().any(|old| !locks.row(old.item_id).is_some_and(|row|
        row.type_id == old.type_id && row.owner_id == old.owner_id && row.location_id == old.location_id
        && row.flag_id == old.flag_id && row.quantity == old.quantity && row.singleton == old.singleton
        && row.jump_clone_id == old.jump_clone_id))
        || shared::escrow_closure(db, &ids).await.map_err(db_err)? != closure {
        return Err(notify_error(messages::CONTRACT_ITEM_MISSING));
    }
    // The same freeze applies when the escrow is lost outright.
    R::ensure_mutable(db, sde, &locks, &closure).await?;
    shared::destroy_escrow(db, &ids, &closure, &locks).await.map_err(db_err)?;
    Ok(())
}


pub fn max_outstanding(snapshot: &infinity_service::skills::SkillSnapshot, for_corp: bool) -> i64 {
    let level = |skill: i32| snapshot.level(skill).clamp(0, 5) as usize;
    if for_corp { NUM_CONTRACTS_BY_SKILL_CORP[level(SKILL_CORPORATION_CONTRACTING)] } else { NUM_CONTRACTS_BY_SKILL[level(SKILL_CONTRACTING)] + NUM_CONTRACTS_BY_ADVSKILL[level(SKILL_ADVANCED_CONTRACTING)] }
}

async fn outstanding_counts(db: &(impl Executor + ?Sized), char_id: i64, corp_id: i64) -> Result<shared::OutstandingCounts, CallError> {
    shared::outstanding_counts(db, char_id, corp_id, STATUS_OUTSTANDING).await.map_err(db_err)
}

