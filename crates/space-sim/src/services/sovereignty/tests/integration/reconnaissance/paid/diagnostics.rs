//! One bounded, non-atomic timeout observation of real endpoint authority.
//! Diagnostic reads never settle, refill, retry or turn a failed endpoint into success.
use super::super::super::fixture::Fixture;
use crate::client::Client;
use infinity_storage::dao::{items::loading::{self,ItemQuery},sovereignty::{capture,nodes,campaigns}};
use infinity_wire::macho::Address;
use marshal::Value;
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};

/// Forward the real channel deliveries unchanged to the Client's original inbox.
/// Retain only a bounded collection of actual business refusal notices.
pub(super) fn received(
    receiver:&mut tokio::sync::mpsc::UnboundedReceiver<(String,Vec<Value>)>,
    original:&crate::space::NotifyTx, remote:&mut Vec<Vec<Value>>, omitted:&mut usize,
) {
    while let Ok((event,args))=receiver.try_recv() {
        if event=="OnRemoteMessage" {
            if remote.len()<32 {remote.push(args.clone());}else{*omitted+=1;}
        }
        let _=original.send((event,args));
    }
}

pub(super) async fn snapshot(f:&Fixture,client:&mut Client,pilot:usize,system:i64,target:i64,activation:Option<Arc<AtomicBool>>) {
    eprintln!("recon timeout snapshot BEGIN target={target} pilot={pilot}; observations are sequential/non-atomic; persisted fuel is NOT actor pending consumption");
    // These packets are already queued by the actual Client, not reconstructed
    // errors. Decode the production broadcast envelope without mutating it.
    for packet in &client.outbox {
        if matches!(&packet.destination,Address::Broadcast {broadcast_id,..} if broadcast_id.as_text().as_deref()==Some("OnRemoteMessage")) {
            let decoded=packet.body.first().and_then(Value::items).and_then(|body|body.get(1))
                .and_then(Value::as_bytes).map(marshal::loads);
            eprintln!("recon timeout actual Client queued OnRemoteMessage={decoded:?}");
        }
    }
    let reads=async {
        let anchor=capture::read(&f.resources.db,target).await;
        eprintln!("recon timeout persisted capture={anchor:?}");
        let node=nodes::read(&f.resources.db,target).await;
        eprintln!("recon timeout persisted node={node:?}");
        if let Ok(Some(node))=node {
            eprintln!("recon timeout persisted campaign={:?}",campaigns::read(&f.resources.db,node.campaign_id).await);
        }else{
            eprintln!("recon timeout persisted Hub campaign={:?}",campaigns::for_hub(&f.resources.db,target).await);
        }
        let fuel=loading::load_items(&f.resources.db,ItemQuery::Id(f.ids.fuel[pilot])).await;
        eprintln!("recon timeout persisted fuel (not pending)={:?}",fuel.map(|rows|rows.into_iter().map(|row|(row.item_id,row.type_id,row.location_id,row.quantity)).collect::<Vec<_>>()));
        let module=f.ids.modules[pilot];
        let active=crate::services::combat::state().active.get(&module).map(|active|active.stop.load(Ordering::Relaxed));
        eprintln!("recon timeout active entry stop flag={active:?}");
        let actor=f.resources.world.with(system,move |actor| {
            let cycle=activation.as_ref().and_then(|token|crate::space::sovereignty::links::cycle(actor,module,token));
            let proof=cycle.map(|proof|format!("target={} epoch={} contributor={:?} membership_generation={} scoring={} expires_sim={} publication_pending={} activation_stopped={} valid_paid={}",
                proof.target_item_id,proof.target_epoch,proof.contributor,proof.membership_generation,proof.scoring,proof.expires_sim,proof.publication_pending,
                proof.activation.load(Ordering::Relaxed),crate::space::sovereignty::links::valid_paid(actor,&proof)));
            (actor.now_ms(),proof,actor.ball(target).map(|ball|ball.slim.clone()))
        }).await;
        eprintln!("recon timeout actor (now_ms, original cycle proof, target slim)={actor:?}");
    };
    if tokio::time::timeout(std::time::Duration::from_secs(10),reads).await.is_err() {
        eprintln!("recon timeout snapshot incomplete: bounded 10s diagnostic expired; original endpoint timeout remains failure");
    }
    eprintln!("recon timeout snapshot END target={target}");
}
