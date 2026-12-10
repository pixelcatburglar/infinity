//! Contract lifecycle mechanics for contractProxy, mirroring eve/client/script/ui/shared/neocom/contracts.
//! Uses game contracts and items through database access and immutable SDE types and stations.
//! Requested exchange items retain their identity, state and contents when handed over.
//! Expiry, courier duration, item counts and text lengths use the configured contracts policy.
//! Status transitions are guarded; overdue couriers are completed or failed manually.
//! Auction candidates are rechecked in their settlement transaction.
//! GM expiry advances outstanding deadlines and settles bid auctions in the same transaction.
//! Escrow volume uses client packaged-item rules and the selected logical quantities.
//! Escrow creation refuses roots containing descendants owned by someone else.
//! `OnItemChange` stack quantities are projected to the client display limit; the
//! moved and stored quantities stay exact.
//! Escrow and requested exchanges refuse permanent restrictions and runtime-bound descendants,
//! including loaded charges and pending reloads; final hand-overs recheck the receiving owner.

use infinity_core::time::{filetime_now};
use super::*;
use infinity_storage::dao::contracts::lifecycle as contract_dao;
use infinity_storage::dao::items::loading::Item;
use infinity_core::isk::IskAmount;
use super::money;
use crate::wallets::ownership as wallet_ownership;
use infinity_service::outbox::Notifications;

/// `CreateContract(ContractStruct, confirm)` -> [contractID]: one contract, or one per item
/// for a multi-contract (fitted ships).
pub async fn create<C, R>(c: &Context<'_, C, R>, info: &Value) -> CallResult
where C: TransactionContext<R::Outbox>, R: ContractRuntime,
{
    let (db, world) = (c.db, c.runtime);
    let sde = Arc::clone(c.sde);
    let me = c.session.int("charid").unwrap_or(0);
    let corp = c.session.int("corpid").unwrap_or(0);
    let int = |k: &str| field(info, k).and_then(|v| v.as_int()).unwrap_or(0);
    let money = |k: &str| -> Result<i128, CallError> {
        let amount = match field(info, k) {
            None => Ok(IskAmount::ZERO),
            Some(Value::Int(value)) => IskAmount::from_whole_isk(i128::from(*value)).ok_or(infinity_core::isk::AmountError),
            Some(Value::Float(value)) => IskAmount::from_isk(*value),
            _ => Err(infinity_core::isk::AmountError),
        }.map_err(|_| notify_error(messages::CONTRACT_AMOUNT_NEGATIVE))?;
        if amount.is_negative() { return Err(notify_error(messages::CONTRACT_AMOUNT_NEGATIVE)); }
        Ok(amount.cents())
    };
    let text = |k: &str, max: usize| value_text(field(info, k), max);
    let for_corp = truthy(field(info, "forCorp"));
    let wallet_key = if for_corp {
        i32::try_from(c.session.int("corpAccountKey").unwrap_or(0)).map_err(|_| notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED))?
    } else { ACCOUNT_CASH };
    let owner = wallet_ownership::actor_owner(me, corp, for_corp, wallet_key);
    let source_flag = i32::try_from(int("startStationDivision")).unwrap_or(0);
    let kind = int("contractType") as i32;
    if ![TYPE_ITEM_EXCHANGE, TYPE_AUCTION, TYPE_COURIER].contains(&kind) {
        return Err(notify_error(messages::CONTRACT_TYPE_REQUIRED));
    }
    let (price, reward, collateral) = (money("price")?, money("reward")?, money("collateral")?);
    let start = station(c.sde, int("startStationID"))?;
    let end = if kind == TYPE_COURIER { Some(station(c.sde, int("destinationID"))?) } else { None };
    let assignee = int("assignedToID");
    if assignee == owner.id {
        return Err(notify_error(messages::CONTRACT_SELF_ASSIGNMENT_FORBIDDEN));
    }
    let policy = &infinity_config::game().contracts;
    let minutes = i128::from(int("minutesExpire")).clamp(
        i128::from(policy.expiry_min_minutes),
        i128::from(policy.expiry_max_days) * i128::from(FILETIME_DAY / FILETIME_MINUTE),
    );
    let num_days = if kind == TYPE_COURIER {
        i32::try_from(int("numDays").clamp(policy.courier_min_days, policy.courier_max_days)).unwrap_or(i32::MAX)
    } else { 0 };
    let (title, description) = (
        text("title", usize::try_from(policy.title_max_len).unwrap_or(usize::MAX)),
        text("description", usize::try_from(policy.description_max_len).unwrap_or(usize::MAX)),
    );
    let mut items: Vec<(i64, i64)> = field(info, "itemList")
        .and_then(|v| v.items())
        .unwrap_or(&[])
        .iter()
        .map(|e| match e.items() {
            Some([id, qty, ..]) => id.as_int().zip(qty.as_int()).filter(|(_, qty)| *qty > 0),
            _ => None,
        }.ok_or_else(|| notify_error(messages::CONTRACT_ITEM_QUANTITY_INSUFFICIENT)))
        .collect::<Result<_, _>>()?;
    let mut requested = Vec::new();
    if kind == TYPE_ITEM_EXCHANGE {
        if let Some(value) = field(info, "requestItemTypeList") {
            let entries = value.items().ok_or_else(|| notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING))?;
            for entry in entries {
                let (type_id, qty) = match entry.items() {
                    Some([t, q, ..]) => (t.as_int(), q.as_int()),
                    _ => (None, None),
                };
                let type_id = type_id.and_then(|v| i32::try_from(v).ok()).filter(|v| *v > 0)
                    .ok_or_else(|| notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING))?;
                let qty = qty.filter(|v| *v > 0)
                    .ok_or_else(|| notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING))?;
                if sde.types.get(type_id).is_none() || requested.iter().any(|(t, _)| *t == type_id) {
                    return Err(notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING));
                }
                requested.push((type_id, qty));
            }
        }
    }
    match kind {
        TYPE_AUCTION if items.is_empty() => return Err(notify_error(messages::AUCTION_REQUIRES_ITEMS)),
        TYPE_AUCTION if collateral > 0 && collateral < price => return Err(notify_error(messages::BUYOUT_BELOW_START_PRICE)),
        TYPE_COURIER if items.is_empty() => return Err(notify_error(messages::COURIER_REQUIRES_ITEMS)),
        TYPE_ITEM_EXCHANGE if items.is_empty() && requested.is_empty() => return Err(notify_error(messages::ITEM_EXCHANGE_REQUIRES_OFFER_OR_REQUEST)),
        _ => {}
    }
    if items.len() as u128 > policy.max_items as u128 || requested.len() as u128 > policy.max_items as u128 {
        return Err(notify_error(messages::CONTRACT_ITEM_LIMIT_EXCEEDED));
    }
    let multi = truthy(field(info, "multiContract")) && items.len() > 1;
    items.sort_unstable_by_key(|(id, _)| *id);
    let groups: Vec<Vec<(i64, i64)>> = if multi { items.iter().map(|i| vec![*i]).collect() } else { vec![items] };

    let _trading = lock().await;
    let now = filetime_now();
    let start_id = start.id;
    let end_id = end.map(|s| s.id).unwrap_or(0);
    let input = Arc::new((groups, requested, title, description));
    let created = db.transaction(
        |db, outbox: &mut R::Outbox| {
            let input = Arc::clone(&input);
            let sde = Arc::clone(&sde);
            Box::pin(async move {
    let (groups, requested, title, description) = &*input;
    if for_corp { ownership::authorize_corporate_action(db, me, corp, wallet_key).await?; }
    let source = custody::issuer_source(db, me, corp, for_corp, start_id, source_flag).await?;
    let skills = infinity_service::skills::snapshot_at(db, &sde, me, now).await?;
    let counts = shared::outstanding_counts(db, me, corp, STATUS_OUTSTANDING).await.map_err(db_err)?;
    let internal = assignee != 0 && (assignee == corp || infinity_storage::dao::characters::members::active_ids(db, corp).await.map_err(db_err)?.contains(&assignee));
    let open = match (for_corp, internal) {
        (true, true) => counts.my_corp_total,
        (true, false) => counts.non_corp_for_my_corp,
        (false, true) => counts.my_char_total,
        (false, false) => counts.non_corp_for_my_char,
    };
    let cap = if internal { MAX_INTERNAL_CONTRACTS } else { max_outstanding(&skills, for_corp) };
    if open + groups.len() as i64 > cap {
        return Err(notify_error(&messages::contract_limit(open, cap)));
    }
    // Validate the captured source before any escrow mutation.
    let roots: Vec<_> = groups.iter().flatten().map(|(id, _)| *id).collect();
    let preparation = custody::prepare::<R>(db, &sde, &roots, &[]).await?;
    let checked_source = custody::issuer_source(db, me, corp, for_corp, start_id, source_flag).await?;
    if checked_source.owner != source.owner || checked_source.location != source.location || checked_source.flag != source.flag {
        return Err(notify_error(messages::CONTRACT_ITEM_MUST_BE_IN_START_HANGAR));
    }
    let tree = &preparation.closure;
    let tree_items = load_items(db, &sde, ItemQuery::Ids(tree)).await.map_err(db_err)?;
    if tree_items.len() != tree.len() || tree_items.iter().any(|item| item.owner_id != source.owner) {
        return Err(notify_error(messages::CONTRACT_ITEM_MUST_BE_IN_START_HANGAR));
    }
    if tree_items.iter().any(|item| !sde.is_tradable(item.type_id))
        || !infinity_service::soul_bound::transfer_allowed(db, &roots, 0).await? {
        return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
    }
    let mut loaded = HashMap::new();
    for (id, qty) in groups.iter().flatten() {
        let item = load_items(db, &sde, ItemQuery::Id(*id)).await.map_err(db_err)?.pop().ok_or_else(|| notify_error(messages::CONTRACT_ITEM_MISSING))?;
        if item.owner_id != source.owner || item.location_id != source.location || item.flag_id != source.flag {
            return Err(notify_error(messages::CONTRACT_ITEM_MUST_BE_IN_START_HANGAR));
        }
        if item.type_id == TYPE_PLASTIC_WRAP && kind != TYPE_COURIER {
            return Err(notify_error(messages::COURIER_PACKAGE_NOT_TRADEABLE));
        }
        if *qty < 1 || (!item.singleton && *qty > item.quantity) {
            return Err(notify_error(messages::CONTRACT_ITEM_QUANTITY_INSUFFICIENT));
        }
        if loaded.insert(*id, item).is_some() {
            return Err(notify_error(messages::CONTRACT_ITEM_QUANTITY_INSUFFICIENT));
        }
    }
    // The fresh locked closure is also used for the active blueprint check.
    if infinity_storage::dao::industry::has_active_blueprint_job(db, tree).await.map_err(db_err)? {
        return Err(notify_error(messages::industry::BLUEPRINT_ACTIVE));
    }
    let escrow_isk = if kind == TYPE_AUCTION { 0 } else { reward };
    let skill = |id| skills.level(id).clamp(0, infinity_core::consts::dogma::MAX_SKILL_LEVEL);
    let fees = super::fees::calculate(kind, assignee != 0, price, reward, minutes, skill(infinity_core::consts::SKILL_ACCOUNTING), skill(infinity_core::consts::SKILL_BROKER_RELATIONS));
    let tax = if kind == TYPE_ITEM_EXCHANGE { fees.sales_tax } else { 0 };
    let charge = money::amount(escrow_isk)?.checked_add(money::amount(fees.brokers_fee)?)
        .and_then(|v| v.checked_add(money::amount(fees.deposit).ok()?))
        .and_then(|v| v.checked_add(money::amount(tax).ok()?))
        .ok_or(infinity_core::isk::AmountError)?;
    let mut created = vec![];
    for group in groups {
        // Quote the entire charge once; individual journal legs preserve running balances.
        let have = if for_corp { crate::wallets::corp_balance(db, owner.id, owner.wallet_key).await? }
            else { crate::wallets::balance(db, owner.id).await? };
        if have < charge {
            let cap = if for_corp { infinity_core::isk::corporation_client_cap() } else { infinity_core::isk::personal_client_cap() };
            return Err(crate::wallets::not_enough_money_with_cap(have, charge, cap));
        }
        let id = contract_dao::insert(db, &contract_dao::NewContract {
            kind, issuer: me, issuer_corp: corp, assignee, start: start_id, end: end_id,
            price, reward, collateral, title, description, num_days,
            status: STATUS_OUTSTANDING, issued: now, expires: expiry_time(now, minutes),
            paid_deposit: fees.deposit,
            auction_tax_rate: if kind == TYPE_AUCTION { fees.sales_tax_rate } else { 0 },
            auction_tax_maximum: if kind == TYPE_AUCTION { fees.sales_tax_maximum } else { 0 },
            for_corp, issuer_wallet_key: wallet_key, issuer_hangar_flag: source.flag, issuer_source_location: source.location,
        }).await.map_err(db_err)?;
        money::debit(db, outbox, owner, escrow_isk, id, money::REWARD_ADDED, infinity_core::consts::OWNER_SCC, me, now).await?;
        money::debit(db, outbox, owner, fees.brokers_fee, id, money::BROKER, infinity_core::consts::OWNER_SCC, me, now).await?;
        money::debit(db, outbox, owner, fees.deposit, id, money::DEPOSIT, infinity_core::consts::OWNER_SCC, me, now).await?;
        if kind == TYPE_ITEM_EXCHANGE {
            money::debit(db, outbox, owner, fees.sales_tax, id, money::TAX, infinity_core::consts::OWNER_SCC, me, now).await?;
        }
        for (item_id, qty) in group {
            if let Some(item) = loaded.remove(item_id) {
                let quantity = if item.singleton { 1 } else { *qty };
                let root = if !item.singleton && quantity < item.quantity {
                    let root = R::split_stack(db, &sde, Some(&preparation.locks), &item, quantity, source.owner, source.location, source.flag, false).await?;
                    let remaining = Item { quantity: item.quantity - quantity, ..item.clone() };
                    if for_corp {
                        infinity_service::items::notify_corp_item_change(db, outbox, &remaining, vec![(IX_STACK_SIZE, Value::Int(i64::from(item.quantity)))]).await?;
                    } else {
                        infinity_service::items::notify_owner_item_change(outbox, &remaining, me, [(IX_STACK_SIZE, Value::Int(i64::from(item.quantity)))]);
                    }
                    root
                } else {
                    if !infinity_storage::dao::items::inventory::move_item(db, &item, item.location_id, item.flag_id, item.owner_id, item.singleton).await.map_err(db_err)? {
                        return Err(notify_error(messages::CONTRACT_ITEM_MISSING));
                    }
                    item.item_id
                };
                let created = if root != item.item_id { std::slice::from_ref(&root) } else { &[] };
                custody::hand_over::<R>(db, &sde, outbox, &[root], custody::Custody { owner: source.owner, location: -id, flag: FLAG_HANGAR }, source.location, &preparation, created).await?;
                shared::insert_item(db, id, root, item.type_id, quantity).await.map_err(db_err)?;
            }
        }
        for (type_id, qty) in requested {
            contract_dao::insert_requested_item(db, id, *type_id, *qty).await.map_err(db_err)?;
        }
        let volume = volume(db, &sde, id).await?;
        if kind == TYPE_COURIER {
            if volume > MAX_COURIER_VOLUME {
                return Err(user_error(messages::MSG_CON_EXCEEDS_MAX_VOLUME, vec![
                    ("max".into(), Value::Float(MAX_COURIER_VOLUME)),
                    ("vol".into(), Value::Float(volume)),
                ]));
            }
            infinity_service::item_volume::encode_wrap_quantity(volume)?;
        }
        contract_dao::update_volume(db, id, volume).await.map_err(db_err)?;
        ownership::tell(db, outbox, assignee, "OnContractAssigned", id).await?;
        created.push(Value::Int(id));
    }
    outbox.notify_pilot(me, "OnContractCreated", vec![]);
    Ok(created)
            })
        },
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await?;
    for id in &created {
        info!(target: "infinity_server::services::contracts::lifecycle", "contracts: {me} created contract {id:?} (type {kind}) at {start_id}");
    }
    Ok(Value::List(created))
}

fn expiry_time(now: i64, minutes: i128) -> i64 {
    (i128::from(now) + minutes * i128::from(FILETIME_MINUTE)).min(i128::from(i64::MAX)) as i64
}

pub async fn volume(db: &(impl infinity_storage::Executor + ?Sized), sde: &infinity_sde::Sde, id: i64) -> Result<f64, CallError> {
    let entries: Vec<_> = shared::items(db, &[id]).await.map_err(db_err)?.into_iter().filter(|item| item.in_crate).collect();
    let ids: Vec<_> = entries.iter().map(|item| item.item_id.ok_or_else(|| anyhow::anyhow!("contract escrow item missing"))).collect::<Result<_, _>>()?;
    let roots = load_items(db, sde, ItemQuery::Ids(&ids)).await.map_err(db_err)?;
    let mut total = 0.0;
    for (entry, item_id) in entries.iter().zip(ids) {
        let root = roots.iter().find(|root| root.item_id == item_id)
            .ok_or_else(|| anyhow::anyhow!("contract escrow item {item_id} or its SDE type is missing"))?;
        total += infinity_service::item_volume::item_volume(sde, root.type_id, root.singleton, i64::from(root.quantity), Some(entry.quantity))?;
    }
    Ok(total)
}

/// `AcceptContract(contractID, forCorp)` -> the contract.
pub async fn accept<C, R>(c: &Context<'_, C, R>, id: i64, for_corp: bool) -> CallResult
where C: TransactionContext<R::Outbox>, R: ContractRuntime,
{
    let (db, world) = (c.db, c.runtime);
    let me = c.session.int("charid").unwrap_or(0);
    let corp = c.session.int("corpid").unwrap_or(0);
    let wallet_key = if for_corp { i32::try_from(c.session.int("corpAccountKey").unwrap_or(0)).map_err(|_| notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED))? } else { ACCOUNT_CASH };
    let owner = wallet_ownership::actor_owner(me, corp, for_corp, wallet_key);
    let _trading = lock().await;
    let now = filetime_now();
    let sde = Arc::clone(c.sde);
    db.transaction(
        |db, outbox: &mut R::Outbox| {
            let sde = Arc::clone(&sde);
            Box::pin(async move {
            let mut k = contract(db, id).await?;
            if for_corp { ownership::authorize_corporate_action(db, me, corp, wallet_key).await?; }
            if k.status != STATUS_OUTSTANDING || crate::contracts::expired(&k, now) {
                return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
            }
            if crate::contracts::ownership::issuer_owner(&k).id == owner.id {
                return Err(notify_error(messages::CONTRACT_SELF_ACCEPTANCE_FORBIDDEN));
            }
            if !crate::contracts::available_to(&k, db, me, corp).await? {
                return Err(notify_error(messages::CONTRACT_ASSIGNED_TO_OTHER));
            }
            match k.kind {
                TYPE_ITEM_EXCHANGE => {
                    // The requested items must all be in the acceptor's hangar at the start station.
                    let wanted = contract_dao::requested_items(db, id).await.map_err(db_err)?;
                    let source = if for_corp && !wanted.is_empty() {
                        custody::issuer_source(db, me, corp, true, k.start, infinity_core::consts::FLAG_CORP_DELIVERIES).await?
                    } else { custody::receiving(owner.id, k.start) };
                    let mut takes = vec![];
                    let mut types = std::collections::HashSet::new();
                    for w in &wanted {
                        let (type_id, qty) = (w.type_id, w.quantity);
                        if type_id <= 0 || qty <= 0 || !types.insert(type_id) || sde.types.get(type_id).is_none() {
                            return Err(notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING));
                        }
                        let stacks = load_items(db, &sde, ItemQuery::OwnerLocationFlagTypeDescending(source.owner, source.location, source.flag, type_id)).await.map_err(db_err)?;
                        let have: i128 = stacks.iter().map(|s| if s.singleton { 1 } else { i128::from(s.quantity.max(0)) }).sum();
                        if have < i128::from(qty) {
                            return Err(notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING));
                        }
                        let mut left = qty;
                        for item in stacks {
                            if left == 0 { break; }
                            let n = if item.singleton { 1 } else { item.quantity.min(left) };
                            if n <= 0 { continue; }
                            left -= n;
                            takes.push((item, n));
                        }
                    }
                    takes.sort_unstable_by_key(|(item, _)| item.item_id);
                    let ids: Vec<_> = takes.iter().map(|(item, _)| item.item_id).collect();
                    let escrow = escrowed_ids(db, id).await?;
                    let mut transfer_roots = ids.clone();
                    transfer_roots.extend_from_slice(&escrow);
                    let preparation = custody::prepare::<R>(db, &sde, &transfer_roots, &[]).await?;
                    if for_corp && !wanted.is_empty() {
                        let checked = custody::issuer_source(db, me, corp, true, k.start, infinity_core::consts::FLAG_CORP_DELIVERIES).await?;
                        if checked.owner != source.owner || checked.location != source.location || checked.flag != source.flag {
                            return Err(notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING));
                        }
                    }
                    if takes.iter().any(|(item, _)| !preparation.locks.row(item.item_id).is_some_and(|row|
                        row.matches_item_metadata(item) && row.jump_clone_id.is_none())) {
                        return Err(notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING));
                    }
                    let requested_tree = load_items(db, &sde, ItemQuery::Ids(&preparation.closure)).await.map_err(db_err)?;
                    if requested_tree.iter().any(|item| !sde.is_tradable(item.type_id))
                        || !infinity_service::soul_bound::transfer_allowed(db, &ids, 0).await? {
                        return Err(notify_error(messages::soul_bound::TRANSFER_FORBIDDEN));
                    }
                    let tree = infinity_storage::dao::trades::descendants(db, &ids).await.map_err(db_err)?;
                    if !infinity_storage::dao::items::reservations::reserved(db, &tree).await.map_err(db_err)?.is_empty() {
                        return Err(notify_error(messages::trade::TRADE_ITEM_RESERVED));
                    }
                    if infinity_storage::dao::industry::has_active_blueprint_job(db, &tree).await.map_err(db_err)? {
                        return Err(notify_error(messages::industry::BLUEPRINT_ACTIVE));
                    }
                    money::debit(db, outbox, owner, k.price, id, money::PRICE, ownership::issuer_owner(&k).id, me, now).await?;
                    let mut roots = Vec::new();
                    let mut created = Vec::new();
                    for (item, quantity) in takes {
                        let item_id = if !item.singleton && quantity < item.quantity {
                            let id = R::split_stack(db, &sde, Some(&preparation.locks), &item, quantity, source.owner, source.location, source.flag, false).await?;
                            created.push(id);
                            let remaining = Item { quantity: item.quantity - quantity, ..item.clone() };
                            if for_corp {
                                infinity_service::items::notify_corp_item_change(db, outbox, &remaining, vec![(IX_STACK_SIZE, Value::Int(i64::from(item.quantity)))]).await?;
                            } else {
                                infinity_service::items::notify_owner_item_change(outbox, &remaining, me, [(IX_STACK_SIZE, Value::Int(i64::from(item.quantity)))]);
                            }
                            id
                        } else {
                            if !infinity_storage::dao::items::inventory::move_item(db, &item, item.location_id, item.flag_id, item.owner_id, item.singleton).await.map_err(db_err)? {
                                return Err(notify_error(messages::CONTRACT_REQUIRED_ITEMS_MISSING));
                            }
                            item.item_id
                        };
                        roots.push(item_id);
                    }
                    custody::hand_over::<R>(db, &sde, outbox, &roots, custody::receiving(crate::contracts::ownership::issuer_owner(&k).id, k.start), source.location, &preparation, &created).await?;
                    money::credit(db, outbox, ownership::issuer_owner(&k), k.price, id, money::PRICE, owner.id, me, now).await?;
                    money::credit(db, outbox, owner, k.reward, id, money::REWARD, ownership::issuer_owner(&k).id, me, now).await?;
                    custody::hand_over::<R>(db, &sde, outbox, &escrow, custody::receiving(owner.id, k.start), -id, &preparation, &[]).await?;
                    if !contract_dao::accept_exchange(db, id, STATUS_OUTSTANDING, owner.id, wallet_key, now, STATUS_FINISHED, now).await.map_err(db_err)? {
                        return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
                    }
                    money::credit(db, outbox, ownership::issuer_owner(&k), k.paid_deposit, id, money::DEPOSIT_REFUND, infinity_core::consts::OWNER_SCC, me, now).await?;
                    k.paid_deposit = 0;
                    k.acceptor = owner.id;
                    k.acceptor_wallet_key = wallet_key;
                    k.accepted = now;
                    k.completed = now;
                    k.status = STATUS_FINISHED;
                    ownership::tell(db, outbox, crate::contracts::ownership::issuer_owner(&k).id, "OnContractCompleted", id).await?;
                }
                TYPE_COURIER => {
                    money::debit(db, outbox, owner, k.collateral, id, money::COLLATERAL, ownership::issuer_owner(&k).id, me, now).await?;
                    let dest = custody::receiving(owner.id, k.start);
                    let quantity = i64::from(infinity_service::item_volume::encode_wrap_quantity(k.volume)?);
                    let wrap = contract_dao::insert_package(db, TYPE_PLASTIC_WRAP, owner.id, dest.location, dest.flag, quantity, &messages::contract_package_name(id)).await.map_err(db_err)?;
                    let item = load_items(db, &sde, ItemQuery::Id(wrap)).await.map_err(db_err)?.pop().ok_or_else(|| notify_error(messages::CONTRACT_ITEM_MISSING))?;
                    if for_corp {
                        infinity_service::items::notify_corp_item_change(db, outbox, &item, vec![(IX_LOCATION_ID, Value::Int(LOCATION_JUNKYARD))]).await?;
                    } else {
                        if transfers::docked(db, me).await.map_err(db_err)? == Some(k.start) {
                            infinity_service::items::notify_owner_item_change(outbox, &item, me, [(IX_LOCATION_ID, Value::Int(LOCATION_JUNKYARD))]);
                        }
                    }
                    if !contract_dao::accept_courier(db, id, STATUS_OUTSTANDING, owner.id, wallet_key, now, STATUS_IN_PROGRESS, wrap).await.map_err(db_err)? {
                        return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
                    }
                    money::credit(db, outbox, ownership::issuer_owner(&k), k.paid_deposit, id, money::DEPOSIT_REFUND, infinity_core::consts::OWNER_SCC, me, now).await?;
                    k.paid_deposit = 0;
                    k.acceptor = owner.id;
                    k.acceptor_wallet_key = wallet_key;
                    k.accepted = now;
                    k.status = STATUS_IN_PROGRESS;
                    k.package = Some(wrap);
                    ownership::tell(db, outbox, crate::contracts::ownership::issuer_owner(&k).id, "OnContractAccepted", id).await?;
                }
                _ => return Err(notify_error(messages::AUCTION_ONLY_BIDDABLE)),
            }
            Ok(crate::contracts::contract_keyval(&k, &sde))
            })
        },
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await.map(|value| {
        info!(target: "infinity_server::services::contracts::lifecycle", "contracts: {me} accepted contract {id}");
        value
    })
}

/// `CompleteContract(contractID, status)`: deliver a courier package (finished), give one up
/// or call an overdue one in (failed), or turn down a contract assigned to you (rejected).
pub async fn complete<C, R>(c: &Context<'_, C, R>, id: i64, status: i32) -> CallResult
where C: TransactionContext<R::Outbox>, R: ContractRuntime,
{
    let (db, world) = (c.db, c.runtime);
    let sde = c.sde;
    let me = c.session.int("charid").unwrap_or(0);
    let corp = c.session.int("corpid").unwrap_or(0);
    let session_wallet = i32::try_from(c.session.int("corpAccountKey").unwrap_or(0)).unwrap_or(0);
    let _trading = lock().await;
    let now = filetime_now();
    db.transaction(
        |db, outbox: &mut R::Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
            let sde = &*sde;
            let mut k = contract(db, id).await?;
            match status {
                STATUS_FINISHED => {
                    let members = if k.acceptor == corp && corporation::is_player_corp(corp) { infinity_storage::dao::characters::members::active_ids(db, corp).await.map_err(db_err)? } else { Vec::new() };
                    if k.kind != TYPE_COURIER || k.status != STATUS_IN_PROGRESS || !(k.acceptor == me || members.contains(&me)) {
                        return Err(notify_error(messages::COURIER_DELIVERY_REQUIRES_ACCEPTOR));
                    }
                    let wrap = match k.package {
                        Some(w) => load_items(db, sde, ItemQuery::Id(w)).await.map_err(db_err)?.pop(),
                        None => None,
                    };
                    let Some(wrap) = wrap.filter(|w| w.location_id == k.end && (w.owner_id == me || (w.owner_id == k.acceptor && k.acceptor == corp && corporation::is_player_corp(corp)))) else {
                        return Err(notify_error(messages::COURIER_PACKAGE_MUST_BE_AT_DESTINATION));
                    };
                    let roots = escrowed_ids(db, id).await?;
                    let preparation = custody::prepare::<R>(db, sde, &roots, &[wrap.item_id]).await?;
                    if !preparation.locks.row(wrap.item_id).is_some_and(|row|
                        row.matches_item_metadata(&wrap) && row.jump_clone_id.is_none()) {
                        return Err(notify_error(messages::COURIER_PACKAGE_MUST_BE_AT_DESTINATION));
                    }
                    custody::remove_package::<R>(db, outbox, &wrap).await?;
                    custody::hand_over::<R>(db, sde, outbox, &roots, custody::receiving(crate::contracts::ownership::issuer_owner(&k).id, k.end), -id, &preparation, &[]).await?;
                    money::credit(db, outbox, ownership::acceptor_owner(&k), k.reward, id, money::REWARD, ownership::issuer_owner(&k).id, me, now).await?;
                    money::credit(db, outbox, ownership::acceptor_owner(&k), k.collateral, id, money::COLLATERAL_REFUND, ownership::issuer_owner(&k).id, me, now).await?;
                    set_status(db, &mut k, STATUS_FINISHED, now).await?;
                    ownership::tell(db, outbox, crate::contracts::ownership::issuer_owner(&k).id, "OnContractCompleted", id).await?;
                }
                STATUS_FAILED => {
                    let issuer_action = (crate::contracts::ownership::issuer_owner(&k).id == me || (k.for_corp && k.issuer_corp == corp)) && crate::contracts::overdue(&k, now);
                    let acceptor_action = k.acceptor == me || (k.acceptor == corp && corporation::is_player_corp(corp));
                    if k.kind != TYPE_COURIER || k.status != STATUS_IN_PROGRESS || !(acceptor_action || issuer_action) {
                        return Err(notify_error(messages::COURIER_CANNOT_BE_FAILED_NOW));
                    }
                    if acceptor_action && k.acceptor == corp { ownership::authorize_corporate_action(db, me, corp, k.acceptor_wallet_key).await?; }
                    else if issuer_action && k.for_corp { ownership::authorize_corporate_action(db, me, corp, k.issuer_wallet_key).await?; }
                    money::credit(db, outbox, ownership::issuer_owner(&k), k.collateral, id, money::COLLATERAL_PAYOUT, k.acceptor, me, now).await?;
                    money::credit(db, outbox, ownership::issuer_owner(&k), k.reward, id, money::REWARD_REFUND, k.acceptor, me, now).await?;
                    let wrap = match k.package {
                        Some(w) => load_items(db, sde, ItemQuery::Id(w)).await.map_err(db_err)?.pop(),
                        None => None,
                    };
                    match wrap {
                        Some(w) => {
                            let destination = custody::Custody { owner: w.owner_id, location: w.location_id, flag: w.flag_id };
                            let roots = escrowed_ids(db, id).await?;
                            let preparation = custody::prepare::<R>(db, sde, &roots, &[w.item_id]).await?;
                            if !preparation.locks.row(w.item_id).is_some_and(|row|
                                row.matches_item_metadata(&w) && row.jump_clone_id.is_none()) {
                                return Err(notify_error(messages::CONTRACT_ITEM_MISSING));
                            }
                            custody::remove_package::<R>(db, outbox, &w).await?;
                            custody::hand_over::<R>(db, sde, outbox, &roots, destination, -id, &preparation, &[]).await?;
                        }
                        None => destroy_escrow::<R>(db, sde, id).await?,
                    }
                    set_status(db, &mut k, STATUS_FAILED, now).await?;
                    ownership::tell(db, outbox, if issuer_action { k.acceptor } else { crate::contracts::ownership::issuer_owner(&k).id }, "OnContractFailed", id).await?;
                }
                STATUS_REJECTED => {
                    if k.status != STATUS_OUTSTANDING || k.assignee == 0 || !(k.assignee == me || k.assignee == corp) {
                        return Err(notify_error(messages::CONTRACT_ASSIGNEE_REQUIRED_TO_REJECT));
                    }
                    if k.assignee == corp && corporation::is_player_corp(corp) {
                        ownership::authorize_corporate_action(db, me, corp, session_wallet).await?;
                    }
                    set_status(db, &mut k, STATUS_REJECTED, now).await?;
                    ownership::tell(db, outbox, crate::contracts::ownership::issuer_owner(&k).id, "OnContractRejected", id).await?;
                }
                _ => return Err(notify_error(messages::CONTRACT_STATUS_TRANSITION_INVALID)),
            }
            Ok(Value::Bool(true))
        })},
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await.map(|value| {
        info!(target: "infinity_server::services::contracts::lifecycle", "contracts: {me} set contract {id} to status {status}");
        value
    })
}

/// The issuer takes an outstanding (or expired, or rejected) contract back with its escrow.
pub async fn delete_one<C, R>(c: &Context<'_, C, R>, id: i64) -> Result<(), CallError>
where C: TransactionContext<R::Outbox>, R: ContractRuntime,
{
    let (db, sde, world) = (c.db, c.sde, c.runtime);
    let me = c.session.int("charid").unwrap_or(0);
    let corp = c.session.int("corpid").unwrap_or(0);
    let now = filetime_now();
    db.transaction(
        |db, outbox: &mut R::Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
            let sde = &*sde;
            let mut k = contract(db, id).await?;
            if !(if k.for_corp { k.issuer_corp == corp } else { k.issuer == me }) || !(k.status == STATUS_OUTSTANDING || k.status == STATUS_REJECTED) {
                return Err(notify_error(messages::CONTRACT_ISSUER_REQUIRED_TO_DELETE));
            }
            if k.for_corp { ownership::authorize_corporate_action(db, me, corp, k.issuer_wallet_key).await?; }
            if k.kind == TYPE_AUCTION && shared::top_bid(db, id).await.map_err(db_err)?.is_some() {
                return Err(notify_error(messages::BIDDED_AUCTION_CANNOT_BE_DELETED));
            }
            let roots = escrowed_ids(db, id).await?;
            let destination = custody::issuer_return(db, &k).await?;
            let preparation = custody::prepare::<R>(db, sde, &roots, &[]).await?;
            let checked = custody::issuer_return(db, &k).await?;
            if checked.owner != destination.owner || checked.location != destination.location || checked.flag != destination.flag {
                return Err(notify_error(messages::CONTRACT_ITEM_MISSING));
            }
            custody::hand_over::<R>(db, sde, outbox, &roots, destination, -id, &preparation, &[]).await?;
            if k.kind != TYPE_AUCTION {
                money::credit(db, outbox, ownership::issuer_owner(&k), k.reward, id, money::REWARD_REFUND, infinity_core::consts::OWNER_SCC, me, now).await?;
            }
            set_status(db, &mut k, STATUS_DELETED, now).await?;
            Ok(())
        })},
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await?;
    info!(target: "infinity_server::services::contracts::lifecycle", "contracts: {me} deleted contract {id}");
    Ok(())
}

/// `PlaceBid(contractID, amount, forCorp)`; a bid at the buyout wins at once.
pub async fn place_bid<C, R>(c: &Context<'_, C, R>, id: i64, amount: f64, for_corp: bool) -> CallResult
where C: TransactionContext<R::Outbox>, R: ContractRuntime,
{
    let (db, world) = (c.db, c.runtime);
    let sde = c.sde;
    let amount = IskAmount::from_isk(amount).map_err(|_| notify_error(messages::BID_MUST_EXCEED_CURRENT_AND_START))?.cents();
    let me = c.session.int("charid").unwrap_or(0);
    let corp = c.session.int("corpid").unwrap_or(0);
    let wallet_key = if for_corp { i32::try_from(c.session.int("corpAccountKey").unwrap_or(0)).map_err(|_| notify_error(messages::DEPARTMENT_WALLET_WITHDRAW_UNAUTHORIZED))? } else { ACCOUNT_CASH };
    let owner = wallet_ownership::actor_owner(me, corp, for_corp, wallet_key);
    let _trading = lock().await;
    let now = filetime_now();
    let (amount, buyout) = db.transaction(
        |db, outbox: &mut R::Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
    let sde = &*sde;
    let mut k = contract(db, id).await?;
    if for_corp { ownership::authorize_corporate_action(db, me, corp, wallet_key).await?; }
    if k.kind != TYPE_AUCTION || k.status != STATUS_OUTSTANDING || crate::contracts::expired(&k, now) {
        return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
    }
    if crate::contracts::ownership::issuer_owner(&k).id == owner.id {
        return Err(notify_error(messages::AUCTION_SELF_BID_FORBIDDEN));
    }
    if !crate::contracts::available_to(&k, db, me, corp).await? {
        return Err(notify_error(messages::AUCTION_ASSIGNED_TO_OTHER));
    }
    let mut amount = amount;
    let top = shared::top_bid(db, id).await.map_err(db_err)?;
    if amount < 0 || amount < k.price || top.as_ref().is_some_and(|bid| amount <= bid.amount) {
        return Err(notify_error(messages::BID_MUST_EXCEED_CURRENT_AND_START));
    }
    let buyout = k.collateral > 0 && amount >= k.collateral;
    if buyout {
        amount = k.collateral;
    }
    money::debit(db, outbox, owner, amount, id, money::AUCTION_BID, ownership::issuer_owner(&k).id, me, now).await?;
    if let Some(bid) = top {
        money::credit(db, outbox, wallet_ownership::FinancialOwner { id: bid.bidder_id, wallet_key: bid.wallet_key }, bid.amount, id, money::BID_REFUND, ownership::issuer_owner(&k).id, me, now).await?;
        ownership::tell(db, outbox, bid.bidder_id, "OnContractOutbid", id).await?;
    }
    contract_dao::insert_bid(db, id, owner.id, wallet_key, amount, now).await.map_err(db_err)?;
    if buyout {
        settle::<R>(db, sde, outbox, &mut k, owner, amount, me, now).await?;
        ownership::tell(db, outbox, crate::contracts::ownership::issuer_owner(&k).id, "OnContractBuyout", id).await?;
    }
    Ok((amount, buyout))
        })},
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await?;
    info!(target: "infinity_server::services::contracts::lifecycle", "contracts: {me} bid {amount} cents on auction {id}");
    if buyout {
        info!(target: "infinity_server::services::contracts::lifecycle", "contracts: auction {id} went to {me} for {amount} cents");
    }
    Ok(Value::Bool(true))
}

/// An auction won: the items go to the winner at the start station, the bid to the issuer.
async fn settle<R: ContractRuntime>(db: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, outbox: &mut R::Outbox, k: &mut Contract, winner: wallet_ownership::FinancialOwner, amount: i128, actor: i64, now: i64) -> Result<(), CallError> {
    let roots = escrowed_ids(db, k.id).await?;
    let preparation = custody::prepare::<R>(db, sde, &roots, &[]).await?;
    custody::hand_over::<R>(db, sde, outbox, &roots, custody::receiving(winner.id, k.start), -k.id, &preparation, &[]).await?;
    money::credit(db, outbox, ownership::issuer_owner(k), amount, k.id, money::AUCTION_SOLD, winner.id, actor, now).await?;
    money::credit(db, outbox, ownership::issuer_owner(&k), k.paid_deposit, k.id, money::DEPOSIT_REFUND, infinity_core::consts::OWNER_SCC, actor, now).await?;
    money::debit(db, outbox, ownership::issuer_owner(k), super::fees::sales_tax_amount(amount, k.auction_tax_rate, k.auction_tax_maximum), k.id, money::TAX, infinity_core::consts::OWNER_SCC, actor, now).await?;
    k.acceptor = winner.id;
    k.acceptor_wallet_key = winner.wallet_key;
    set_status(db, k, STATUS_FINISHED, now).await?;
    contract_dao::clear_deposit(db, k.id).await.map_err(db_err)?;
    k.paid_deposit = 0;
    ownership::tell(db, outbox, crate::contracts::ownership::issuer_owner(&k).id, "OnContractCompleted", k.id).await?;
    ownership::tell(db, outbox, winner.id, "OnContractCompleted", k.id).await?;
    Ok(())
}

/// Advance an outstanding deadline, settling a bid auction without reacquiring the economy lock.
pub async fn gm_expire<C, R>(c: &Context<'_, C, R>, id: i64) -> CallResult
where C: TransactionContext<R::Outbox>, R: ContractRuntime,
{
    let _trading = lock().await;
    let now = filetime_now();
    let (db, sde, world) = (c.db, c.sde, c.runtime);
    let actor = c.session.int("charid").unwrap_or(0);
    db.transaction(
        |db, outbox: &mut R::Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let mut k = contract(db, id).await?;
                if k.status != STATUS_OUTSTANDING {
                    return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
                }
                if !contract_dao::expire_outstanding(db, id, k.expires, now, STATUS_OUTSTANDING).await.map_err(db_err)? {
                    return Err(user_error(messages::MSG_CON_CONTRACT_NOT_OUTSTANDING, vec![]));
                }
                if k.kind == TYPE_AUCTION {
                    if let Some(bid) = shared::top_bid(db, id).await.map_err(db_err)? {
                        settle::<R>(db, &sde, outbox, &mut k, wallet_ownership::FinancialOwner { id: bid.bidder_id, wallet_key: bid.wallet_key }, bid.amount, actor, now).await?;
                    }
                }
                Ok(Value::None)
            })
        },
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await
}

pub async fn settle_expired<C: TransactionContext<R::Outbox>, R: ContractRuntime>(db: &C, sde: &Arc<infinity_sde::Sde>, world: &R) -> Result<(), CallError> {
    let _trading = lock().await;
    let now = filetime_now();
    let expired = contract_dao::expired_auctions_with_bids(db, TYPE_AUCTION, STATUS_OUTSTANDING, now).await.map_err(db_err)?;
    for k in expired {
        let id = k.id;
        let settled = settle_expired_candidate(db, sde, world, id, now).await?;
        if let Some((winner, amount)) = settled {
            info!(target: "infinity_server::services::contracts::lifecycle", "contracts: auction {id} went to {winner} for {amount} cents");
        }
    }
    Ok(())
}

pub async fn settle_expired_candidate<C: TransactionContext<R::Outbox>, R: ContractRuntime>(db: &C, sde: &Arc<infinity_sde::Sde>, world: &R, id: i64, now: i64) -> Result<Option<(i64, i128)>, CallError> {
    db.transaction(
        |db, outbox: &mut R::Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let mut k = contract(db, id).await?;
                if k.kind != TYPE_AUCTION || k.status != STATUS_OUTSTANDING || !crate::contracts::expired(&k, now) {
                    return Ok(None);
                }
                if let Some(bid) = shared::top_bid(db, id).await.map_err(db_err)? {
                    let actor = k.issuer;
                    settle::<R>(db, &sde, outbox, &mut k, wallet_ownership::FinancialOwner { id: bid.bidder_id, wallet_key: bid.wallet_key }, bid.amount, actor, now).await?;
                    Ok(Some((bid.bidder_id, bid.amount)))
                } else {
                    Ok(None)
                }
            })
        },
        |value, outbox| std::future::ready(world.dispatch(value, outbox)),
    ).await
}



#[cfg(test)] mod tests;
