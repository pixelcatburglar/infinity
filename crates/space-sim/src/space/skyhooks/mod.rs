//! Actor-owned physical skyhooks, reagent silos and online theft-link proofs.
//! Mirrors orbitalSkyhook/skyhookReagentSilo/linkWithShip slim-item consumers.
//! HP and resistance use the ordinary resident combat record and item-attribute
//! snapshot; this state only owns structure lifecycle, caps and link admission.
//! An interrupted actor never restores or completes an old online link.
mod entities;
pub(crate) mod links;
pub(crate) mod damage;
#[cfg(all(test,feature="tests-content",feature="tests-gateway"))]
pub(crate) mod access_tests;
use std::collections::HashMap;
use infinity_storage::dao::skyhooks::SkyhookRow;
use super::System;

#[derive(Default)]
pub(crate) struct State {
    pub(super) rows: HashMap<i64,SkyhookRow>,
    pub(super) parents: HashMap<i64,i64>,
    pub(super) links: HashMap<i64,links::Link>,
    pub(super) damage: HashMap<i64,damage::Budget>,
}
impl Drop for State {
    fn drop(&mut self) {
        for link in self.links.values() {link.live.store(false,std::sync::atomic::Ordering::Release);}
    }
}
pub(crate) use entities::{prepare,Prepared};

impl System {
    pub(crate) fn skyhook_parent(&self,item:i64)->Option<i64> {
        self.skyhooks.parents.get(&item).copied().or_else(||self.skyhooks.rows.contains_key(&item).then_some(item))
    }
    pub(crate) fn skyhook_row(&self,item:i64)->Option<&SkyhookRow> {self.skyhooks.rows.get(&self.skyhook_parent(item)?)}
    pub(crate) fn update_skyhook(&mut self,row:SkyhookRow) {
        let id=row.item_id;
        if self.skyhooks.rows.get(&id).is_some_and(|old|old.revision>row.revision) {return;}
        if let Some(silo)=row.silo_id { self.skyhooks.parents.insert(silo,id); }
        let repaired=self.skyhooks.rows.get(&id).is_some_and(|old|old.repair_at.is_some()&&row.repair_at.is_none()&&row.reinforced_until.is_none()
            &&row.shield==1.0&&row.armor==1.0&&row.hull==1.0);
        let (owner,alliance)=(row.corporation_id,row.alliance_id.unwrap_or(-1));
        for item in std::iter::once(id).chain(row.silo_id) {
            self.command(item,move |ball,stamp,_| {
                ball.owner_id=owner;ball.corp_id=owner;ball.alliance_id=alliance;
                vec![crate::space::event(stamp,"OnSlimItemChange",vec![marshal::Value::Int(item),ball.slim_item()])]
            });
        }
        self.publish_slim_field(id,"skyhook_state",Some(marshal::Value::Int(crate::services::skyhooks::components::state(&row))));
        self.publish_slim_field(id,"component_activate",Some(marshal::Value::tuple([marshal::Value::Bool(row.active),row.activation_at.map(marshal::Value::Int).unwrap_or(marshal::Value::None)])));
        self.publish_slim_field(id,"skyhook_timer",row.reinforced_until.or(row.repair_at).map(|until|marshal::Value::tuple([marshal::Value::Int(row.deployed_at),marshal::Value::Int(until),marshal::Value::Bool(false)])));
        let cancels=self.skyhooks.links.get(&id).is_some_and(|link|row.link_ship!=Some(link.ship)||row.link_started!=Some(link.started)||!row.window_open||row.corporation_id!=link.corporation);
        self.skyhooks.rows.insert(id,row);
        if repaired {self.repair_skyhook(id);}
        if cancels {self.cancel_skyhook_link(id,false);}
    }
    pub(crate) fn remove_skyhook(&mut self,item:i64) {
        self.cancel_skyhook_link(item,false);
        if let Some(row)=self.skyhooks.rows.remove(&item) {
            if let Some(silo)=row.silo_id {self.skyhooks.parents.remove(&silo);self.destroy_ball(silo);}
            self.destroy_ball(item);
        }
        self.skyhooks.damage.remove(&item);
    }
}

impl System {
    /// Reuse the canonical committed combat-law publication for live affiliation.
    pub(crate) fn refresh_skyhook_affiliation(&mut self,item:i64,corporation:i64,alliance:i64) {
        let Some(parent)=self.skyhook_parent(item) else {return;};
        let Some(row)=self.skyhooks.rows.get_mut(&parent) else {return;};
        row.corporation_id=corporation;
        row.alliance_id=(alliance>0).then_some(alliance);
        let silo=row.silo_id;
        for id in std::iter::once(parent).chain(silo) {
            self.command(id,move |ball,stamp,_| {
                ball.owner_id=corporation;ball.corp_id=corporation;ball.alliance_id=alliance;
                vec![crate::space::event(stamp,"OnSlimItemChange",vec![marshal::Value::Int(id),ball.slim_item()])]
            });
        }
    }
}
