//! Compact authored-policy cases for the continuous-day capital contract.
use super::*;
use infinity_core::consts::FILETIME_DAY as DAY;
use infinity_storage::dao::sovereignty::{policy::PolicyRow, systems::SystemRow};

fn pin() -> PinnedPolicy {
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/sovereignty/policy.lua"));
    let package = super::package(source);
    let registry = Arc::new(Registry { lua: Lua::new(), overrides: Mutex::new(Default::default()), claims: Default::default(),
        content: ContentDefinitions { packages: [("sovereignty".into(), package)].into_iter().collect() } });
    PinnedPolicy::pin(registry, "sovereignty").unwrap()
}
fn claims(ids: &[i64]) -> Vec<SystemRow> {
    ids.iter().map(|&id| SystemRow { system_id:id, hub_item_id:Some(id), claim_corporation_id:Some(8), alliance_id:Some(9), claim_time:Some(0), ownership_epoch:1, revision:1 }).collect()
}
#[test]
fn authored_capital_day_cases_and_claim_epoch_rules() {
    let pin = pin();
    let all = claims(&[41,42,43]);
    let first = pin.council("ownership", &PolicyRow { alliance_id:9, ..Default::default() }, &all[..1], None, None, 0).unwrap();
    assert_eq!((first.current_capital_system, first.last_capital_changed_at, first.capital_change_not_before), (Some(41),Some(0),Some(30*DAY)));
    for (requested, effective) in [(1,30),(25,32),(40,47)] {
        let pending = pin.council("select", &first, &all, Some(42), None, requested*DAY).unwrap();
        assert_eq!(pending.pending_effective_at, Some(effective*DAY));
        let before = pin.council("advance_capital", &pending, &all, None, None, effective*DAY-1).unwrap();
        assert_eq!(before.current_capital_system, Some(41));
        let applied = pin.council("advance_capital", &pending, &all, None, None, effective*DAY).unwrap();
        assert_eq!((applied.current_capital_system, applied.last_capital_changed_at, applied.capital_change_not_before), (Some(42),Some(effective*DAY),Some((effective+30)*DAY)));
        assert_eq!(pin.council("advance_capital", &applied, &all, None, None, (effective+1)*DAY).unwrap(), applied);
    }
    let queued = pin.council("select", &first, &all, Some(42), None, DAY).unwrap();
    assert_eq!(pin.council("select", &queued, &all, Some(42), None, 2*DAY).unwrap(), queued);
    let reselected = pin.council("select", &queued, &all, Some(43), None, 29*DAY).unwrap();
    assert_eq!(reselected.pending_effective_at, Some(36*DAY));
    for operation in ["cancel", "select"] {
        let cancelled = pin.council(operation, &queued, &all, Some(41), None, 2*DAY).unwrap();
        assert_eq!(cancelled.pending_capital_system, None);
        assert_eq!(cancelled.capital_change_not_before, Some(30*DAY));
        assert_eq!(pin.council("cancel", &cancelled, &all, None, None, 3*DAY).unwrap(), cancelled);
    }
    let lost = pin.council("ownership", &queued, &all[1..], None, None, 5*DAY).unwrap();
    assert_eq!((lost.current_capital_system,lost.pending_capital_system,lost.pending_effective_at), (None,Some(42),Some(35*DAY)));
    for (request, effective) in [(6,35),(35,42)] {
        let empty = pin.council("cancel", &lost, &all[1..], None, None, 5*DAY).unwrap();
        let pending = pin.council("select", &empty, &all[1..], Some(42), None, request*DAY).unwrap();
        assert_eq!(pending.pending_effective_at,Some(effective*DAY));
    }
    let singleton = pin.council("ownership", &first, &all[1..2], None, None, 5*DAY).unwrap();
    assert_eq!((singleton.current_capital_system,singleton.pending_effective_at), (None,Some(35*DAY)));
    let regained = pin.council("ownership", &lost, &all, None, None, 10*DAY).unwrap();
    assert_eq!(regained.current_capital_system,None);
    assert_eq!(regained.capital_change_not_before,Some(35*DAY));
    let mut changed = all.clone(); changed[1].ownership_epoch += 1;
    let invalidated = pin.council("ownership", &queued, &changed, None, None, 3*DAY).unwrap();
    assert_eq!(invalidated.pending_capital_system,None);
    assert_eq!(invalidated.capital_change_not_before,Some(30*DAY));
    let late = pin.council("advance_capital", &queued, &all, None, None, 40*DAY).unwrap();
    assert_eq!((late.last_capital_changed_at,late.capital_change_not_before),(Some(40*DAY),Some(70*DAY)));
    let noncapital_loss = pin.council("ownership", &queued, &all[..2], None, None, 5*DAY).unwrap();
    assert_eq!(noncapital_loss.capital_lost_at,None);
    assert_eq!(noncapital_loss.capital_change_not_before,Some(30*DAY));
}

#[test]
fn authored_prime_delay_and_symmetric_window_projection() {
    let pin = pin();
    let row = PolicyRow { alliance_id:9,current_prime_hour:Some(12),..Default::default() };
    for hour in [9,21] {
        let queued = pin.council("prime", &row, &[], None, Some(hour), DAY).unwrap();
        assert_eq!(queued.prime_valid_after,Some(3*DAY));
        assert_eq!(pin.council("advance_prime", &queued, &[], None, None, 3*DAY-1).unwrap().current_prime_hour,Some(12));
        assert_eq!(pin.council("advance_prime", &queued, &[], None, None, 3*DAY).unwrap().current_prime_hour,Some(hour));
    }
    for hour in [8,22] { assert!(pin.council("prime", &row, &[], None, Some(hour), DAY).is_err()); }
    let centre = 100*DAY;
    for adm in [1.0,2.0,6.0] {
        let (start,end) = pin.window(centre,adm).unwrap();
        let expected = infinity_core::time::filetime_ticks_from_hours(18.0/adm).unwrap();
        assert_eq!(end-start,expected);
        assert_eq!(centre-start,end-centre);
    }
}
