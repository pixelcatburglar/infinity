use super::*;
use super::placement::{MIN_CHARACTER_BOUNTY, MIN_CORPORATION_BOUNTY, MIN_ALLIANCE_BOUNTY, MAX_BOUNTY};
use infinity_storage::dao::bounties::Bounty;
use marshal::Value;
#[test]
fn placement_amounts_reject_nonfinite_and_apply_owner_minimums() {
    for kind in [placement::CHARACTER, placement::CORPORATION, placement::ALLIANCE] {
        assert!(!placement::valid_amount(kind, f64::NAN));
        assert!(!placement::valid_amount(kind, f64::INFINITY));
        assert!(!placement::valid_amount(kind, -1.0));
        assert!(!placement::valid_amount(kind, MAX_BOUNTY + 1.0));
        assert!(placement::valid_amount(kind, MAX_BOUNTY));
    }
    assert!(placement::valid_amount(placement::CHARACTER, MIN_CHARACTER_BOUNTY));
    assert!(!placement::valid_amount(placement::CORPORATION, MIN_CORPORATION_BOUNTY - 1.0));
    assert!(!placement::valid_amount(placement::ALLIANCE, MIN_ALLIANCE_BOUNTY - 1.0));
}

#[test]
fn payout_apportionment_conserves_cents_and_breaks_ties_by_owner_id() {
    let shares = shares(&[(1, 300_000_000), (2, 700_000_000)], 400_000_000);
    assert_eq!(shares, vec![120_000_000, 280_000_000]);
    assert_eq!(shares.iter().sum::<i64>(), 400_000_000);
    assert_eq!(super::shares(&[(20, 1), (10, 1), (30, 1)], 2), vec![1, 1, 0]);
    assert_eq!(super::shares(&[(1, 0)], 0), vec![0]);
}

#[test]
fn bounty_wire_row_identifies_unknown_and_affiliations() {
    let bounty = Bounty { target_id: 42, amount: 0.0, corporation_id: None, alliance_id: None };
    let Value::Instance(_, state) = placement::row(&bounty) else { panic!("expected KeyVal"); };
    assert_eq!(state.get("targetID"), Some(&Value::Int(42)));
    assert_eq!(state.get("bounty"), Some(&Value::Float(0.0)));
    assert_eq!(state.get("corporationID"), Some(&Value::None));
    assert_eq!(state.get("allianceID"), Some(&Value::None));
    let affiliated = Bounty { target_id: 42, amount: 0.0, corporation_id: Some(7), alliance_id: Some(9) };
    let Value::Instance(_, state) = placement::row(&affiliated) else { panic!("expected KeyVal"); };
    assert_eq!(state.get("corporationID"), Some(&Value::Int(7)));
    assert_eq!(state.get("allianceID"), Some(&Value::Int(9)));
}

#[test]
fn bounty_pair_wire_shape_keeps_requested_owner_id() {
    let bounty = Bounty { target_id: 42, amount: 0.0, corporation_id: None, alliance_id: None };
    let pairs = placement::pairs(&[bounty]);
    let [pair] = pairs.items().unwrap() else { panic!("expected one pair"); };
    let [id, Value::Instance(_, fields)] = pair.items().unwrap() else { panic!("expected ID and KeyVal"); };
    assert_eq!(*id, Value::Int(42));
    assert_eq!(fields.get("targetID"), Some(id));
}


