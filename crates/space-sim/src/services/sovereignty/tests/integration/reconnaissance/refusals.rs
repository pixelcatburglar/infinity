//! Real ownership-epoch refusal and subsequent target destruction without a campaign.
//! Alliance removal neutralizes the existing physical Hub; only the durable
//! self-destruct calendar is advanced to its committed deadline after a real reclaim.
use super::{paid,disclosures,quit};
use super::super::{fixture::Fixture,native};
use crate::{client::Client,services::{hacking::tests::board,sovereignty::{jobs::DestructPayload,lifecycle}}};
use infinity_storage::dao::sovereignty::{capture,structures,systems};
use marshal::Value;

pub(super) async fn run(f:&Fixture,hacker:&mut Client,hub:i64,original_epoch:i64) {
    let r=&f.resources;
    let system=f.ids.systems[0];
    let bind=Value::tuple([Value::Int(f.ids.alliances[0]),Value::Int(1)]);
    // The real executor director removes the owning member corporation. The
    // shared organization transaction neutralizes its Hub and increments epoch.
    native::call(hacker,"allianceRegistry","DeleteMember",&[Value::Int(f.ids.corps[1])],true,Some(&bind),&Value::None).await.unwrap();
    let neutral=systems::read(&r.db,system).await.unwrap().unwrap();
    assert!(neutral.ownership_epoch>original_epoch);
    assert!(neutral.alliance_id.is_none());
    assert!(structures::read(&r.db,hub).await.unwrap().is_some(),"epoch refusal is distinct from a destroyed target");
    assert!(board::win(hacker).await.is_err(),"the original epoch cannot disclose a still-existing neutral Hub");
    assert!(disclosures(hacker).is_empty());
    assert!(quit(hacker).await.is_err(),"Quit-after-Won preserves the admitted epoch");
    assert!(disclosures(hacker).is_empty());
    let seconds=capture::read(&r.db,hub).await.unwrap().unwrap().capture_time_seconds;
    paid::capture(f,2,system,hub,seconds,0.0).await;
    // The paid-stage client logged off; restore the director's real nearby ship.
    paid::near(f,2,system,hub).await;
    lifecycle::destruct(r.clone(),f.identity(2),hub,true).await.unwrap();
    let pending=structures::read(&r.db,hub).await.unwrap().unwrap();
    let current=systems::read(&r.db,system).await.unwrap().unwrap();
    let job=DestructPayload {item:hub,system,ownership_epoch:current.ownership_epoch,
        system_revision:current.revision,due:pending.self_destruct_due_at.unwrap()};
    lifecycle::finish_destruct_at(r.clone(),job.clone(),job.due).await.unwrap();
    assert!(structures::read(&r.db,hub).await.unwrap().is_none());
    assert!(quit(hacker).await.is_err(),"destroyed target never authorizes the retained Won game");
    assert!(disclosures(hacker).is_empty());
}
