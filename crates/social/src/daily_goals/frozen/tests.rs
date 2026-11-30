//! Frozen reward and JSON preservation checks.
use crate::daily_goals::{frozen, model::{Career, Method, Reward, Template, Category}, ids, GoalSnapshot, MessageRefs};
use infinity_storage::dao::daily_goals::instances::GoalRow;
use infinity_core::binary_amount::BinaryAmount;
#[test]
fn frozen_rewards_preserve_all_units_and_stable_asset_identity() {
    let template = Template { category: Category::Ordinary, omega_required: true, key: "test".into(), target: 1, career: Career::None, method: Method::SpaceJump, rewards: vec![Reward::Isk { amount: infinity_core::isk::IskAmount::parse_decimal("1.25").unwrap() }, Reward::Evermark { amount: 2 }, Reward::SkillPoints { amount: 3 }, Reward::Item { type_id: 4, amount: 5 }, Reward::Plex { whole_units: 6 }] };
    let slot = "ordinary:0";
    let goal = GoalRow { goal_id: ids::goal(1, 2, "v", slot, 0), character_id: 1, kind: "day".into(), period_start: 2, period_end: 3, slot_key: slot.into(), generation: 0, namespace: "daily_goals".into(), version: "v".into(), category: "ordinary".into(), definition: String::new(), target: 1, progress: 0, remainder: BinaryAmount { coefficient: "0".into(), exponent: 0 }, completed_at: None, earned_omega: false, paid: false, voided_at: None, has_unclaimed: false, revision: 0 };
    let rows = frozen::rewards(&goal, &template).unwrap();
    assert_eq!(rows, frozen::rewards(&goal, &template).unwrap());
    assert_eq!(rows.iter().map(|r| r.unit.as_str()).collect::<Vec<_>>(), ["isk", "lp", "sp", "item", "plex"]);
    assert_eq!(rows[0].amount_isk, Some(infinity_core::isk::IskAmount::parse_decimal("1.25").unwrap()));
    assert_eq!(rows[1].issuer_id, Some(infinity_core::consts::CORP_HERALDRY));
    assert_eq!(rows[2].amount_units, Some(3));
    assert_eq!((rows[3].type_id, rows[3].amount_units), (Some(4), Some(5)));
    assert_eq!(rows[4].amount_units, Some(6));
    assert!(rows.iter().all(|r| r.omega_required));
    assert_eq!(rows.iter().map(|r| &r.asset_id).collect::<std::collections::HashSet<_>>().len(), rows.len());
    let mut malformed = goal.clone();
    malformed.definition = "{".into();
    assert!(frozen::validate(&malformed).is_err());
    let snapshot = GoalSnapshot { template, messages: MessageRefs { name: 1, description: 2, help: 3 }, assigner: 1 };
    malformed.definition = serde_json::to_string(&snapshot).unwrap();
    let decoded = frozen::validate(&malformed).unwrap();
    assert_eq!((decoded.messages.name, decoded.messages.description, decoded.messages.help), (1, 2, 3));
}
