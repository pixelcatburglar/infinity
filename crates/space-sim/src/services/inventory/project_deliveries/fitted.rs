//! Existing fitted-module removal composed into the whole office batch.
//! Hull closure locks and every online/charge/bank preflight precede any split.
//! Physical unfit and fitting publication use the canonical shared helpers.
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};
use infinity_core::{consts::{CATEGORY_SHIP, dogma::EFFECT_ONLINE}, messages};
use infinity_service::{call::{db_err, notify_error, CallError}, identity::Identity, items::load_items};
use infinity_storage::{Executor, dao::items::{self, deliveries::LineageRow, loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength, LockedItems}}};
use crate::{db::outbox::Outbox, services::{combat, effects::online::{self, OnlineFences, OnlinePolicy}, fit::Fit, inventory::{destination::Destination, fitting::removal::{ChargeDeposits, unfit_slot}, movement::MoveEffect}, projects::delivery::PreparedBatch}};

pub(super) struct Fittings { closures: BTreeMap<i64, Vec<i64>> }
struct Hull {
    before: online::fitting::FittingBefore,
    bank: combat::banks::BankSnapshot,
    online: BTreeSet<i64>,
    changed: bool,
}
pub(super) struct Validated {
    hulls: BTreeMap<i64, Hull>,
    deposits: ChargeDeposits,
}
impl Fittings {
    pub(super) async fn capture(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde, selected: &[Item], lineage: &[LineageRow]) -> Result<Self, CallError> {
        let mut closures = BTreeMap::new();
        for item in selected {
            if !infinity_service::inventory::is_fitting_flag(item.flag_id) { continue; }
            let hull = lineage.iter().find(|row| row.ancestor.item_id == item.location_id)
                .filter(|row| sde.types.get(row.ancestor.type_id).is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)));
            if hull.is_some() && !closures.contains_key(&item.location_id) {
                let closure = items::inventory::descendants(ex, &[item.location_id]).await.map_err(db_err)?;
                let rows = items::parent_locks::capture(ex, &closure).await.map_err(db_err)?;
                if rows.iter().any(|row| sde.types.get(row.type_id).is_none()) { return Err(super::stale()); }
                closures.insert(item.location_id, closure);
            }
        }
        Ok(Self { closures })
    }
    pub(super) fn requests(&self) -> impl Iterator<Item = LockRequest> + '_ {
        self.closures.values().flatten().map(|&item_id| LockRequest { item_id, strength: LockStrength::Update })
    }
    pub(super) async fn validate_in(&self, tx: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, identity: &Identity,
        selected: &[Item], projects: &PreparedBatch, destination: &Destination, policy: &OnlinePolicy, fences: &OnlineFences,
    ) -> Result<Validated, super::TxError> {
        let mut hulls = BTreeMap::new();
        for (&ship, closure) in &self.closures {
            if items::inventory::descendants(tx, &[ship]).await.map_err(db_err)? != *closure { return Err(super::TxError::Stale); }
            let hull = load_items(tx, sde, ItemQuery::Id(ship)).await.map_err(db_err)?.into_iter().next().ok_or_else(super::stale)?;
            if hull.owner_id != identity.char_id || !hull.singleton { return Err(super::stale().into()); }
            let modules: Vec<_> = selected.iter().filter(|item| item.location_id == ship && infinity_service::inventory::is_fitting_flag(item.flag_id)).collect();
            let charges = items::charges::all(tx, ship).await.map_err(db_err)?;
            let pending = items::pending_reloads::for_ship(tx, ship).await.map_err(db_err)?;
            let online: BTreeSet<_> = items::dogma::online(tx, ship).await.map_err(db_err)?.into_iter().map(|row| row.item_id).collect();
            let fit = Fit::load(tx, Arc::clone(sde), identity.char_id, ship).await?;
            for item in &modules {
                if charges.iter().any(|row| row.flag_id == item.flag_id && row.quantity > 0)
                    || pending.iter().any(|row| row.module_id == item.item_id) {
                    return Err(projects.refusal(item.type_id, None).into());
                }
                if online.contains(&item.item_id) && sde.types.effects(item.type_id).iter().any(|effect| i64::from(effect.effect_id) == EFFECT_ONLINE) {
                    online::validate_online_subject(sde, policy, &hull, item, &fit)?;
                    if crate::services::effects::active_cycle::subject_early_locked(&fit.dogma, item.item_id) {
                        return Err(notify_error(messages::effects::MODE_ACTION_BLOCKED).into());
                    }
                }
            }
            let ids: Vec<_> = modules.iter().map(|item| item.item_id).collect();
            let bank = combat::banks::snapshot(tx, ship, &ids).await?;
            let before = online::fitting::capture_from_fit(tx, sde, fences, identity.char_id, ship, fit).await?;
            hulls.insert(ship, Hull { before, bank, online, changed: false });
        }
        let deposits = ChargeDeposits::capture(tx, sde, destination, &BTreeSet::new()).await?;
        Ok(Validated { hulls, deposits })
    }
}
impl Validated {
    pub(super) async fn unfit_in(&mut self, tx: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox<MoveEffect>,
        item: &Item, destination: &Destination, locks: &LockedItems<'_>, policy: &OnlinePolicy, fences: &OnlineFences,
    ) -> Result<bool, CallError> {
        if !infinity_service::inventory::is_fitting_flag(item.flag_id) { return Ok(false); }
        let Some(hull) = self.hulls.get_mut(&item.location_id) else { return Ok(false); };
        hull.changed |= unfit_slot(tx, sde, outbox, item.location_id, item, destination, policy, fences, &mut self.deposits, None, &hull.online, locks).await?;
        Ok(true)
    }
    pub(super) async fn finish_in(self, tx: &(impl Executor + ?Sized), sde: &Arc<infinity_sde::Sde>, outbox: &mut Outbox<MoveEffect>, identity: &Identity, fences: &OnlineFences) -> Result<(), CallError> {
        for (ship, hull) in self.hulls {
            let fit = online::reconcile_core(tx, sde, outbox, fences, identity.char_id, ship).await?;
            online::fitting::finish(tx, hull.before, fit, outbox).await?;
            for stop in combat::banks::changes(tx, ship, hull.bank).await? { outbox.operation(MoveEffect::Bank(stop)); }
            if hull.changed {
                outbox.notify_client("OnWeaponBanksChanged", vec![marshal::Value::Int(ship), combat::banks(tx, ship).await?]);
            }
        }
        Ok(())
    }
}
