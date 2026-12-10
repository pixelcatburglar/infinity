//! One synthetic source-to-plan check uses the production loader and compiler.
use super::*;
use infinity_sde::achievement_policy::{ContributionProgress, Fact, FactParameter, FactValue};
use std::sync::OnceLock;

fn id(value: u8) -> infinity_content::achievements::Id {
    let mut result = [0; infinity_core::consts::UUID_LEN];
    result[infinity_core::consts::UUID_LEN - 1] = value;
    result
}

#[test]
fn compiles_three_modes_and_exact_reward_selections() {
    let titles = Titles::load(infinity_content::retail::cdn("titles").unwrap()).unwrap();
    let title = *titles.iter().next().unwrap().0;
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = BYTES.get_or_init(|| infinity_content::testing::achievement_bytes(1, title));
    let catalogue = infinity_content::testing::achievements(bytes);
    let types = Types::from_rows(vec![infinity_sde::rows::types::TypeRow {
        type_id: 1, group_id: None, category_id: None, name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None,
        base_price: None, published: None, market_group_id: None, race_id: None,
        icon_id: None, ship_class: None, meta_level: None,
    }], vec![], vec![], vec![], vec![], vec![]);
    let map = Map::from_rows(vec![], vec![], vec![], vec![], vec![], vec![], vec![], vec![]).unwrap();
    let policy = compile(&catalogue, &types, &map, &titles).unwrap();
    let contribution = policy.contributions(&Fact {
        kind: "StargateJumped".into(), amount: u64::MAX, parameters: vec![], member: None,
    });
    assert_eq!(contribution.len(), 2);
    assert_eq!(contribution[0].achievement, id(2));
    assert_eq!(contribution[0].progress, ContributionProgress::Cumulative(u64::MAX));
    let member = FactValue { value_type: "solarsystem".into(), value: "1".into() };
    let contribution = policy.contributions(&Fact {
        kind: "SolarSystemVisited".into(), amount: 1, parameters: vec![], member: Some(member.clone()),
    });
    assert_eq!(contribution[0].progress, ContributionProgress::Members(vec![member]));
    let member = FactValue { value_type: "achievement".into(), value: infinity_content::uuid_text::format(&id(2)) };
    let contribution = policy.contributions(&Fact {
        kind: "AchievementCompleted".into(), amount: 1,
        parameters: vec![FactParameter { key: "achievement".into(), values: vec![member.clone()] }], member: Some(member.clone()),
    });
    assert_eq!(contribution[0].achievement, id(3));
    assert_eq!(contribution[0].progress, ContributionProgress::Members(vec![member]));
    let plan = policy.settlement(&id(2), &id(15)).unwrap();
    assert_eq!(plan.points, 1);
    assert_eq!(plan.reward_ids, vec![id(10), id(16), id(11), id(12)]);
    assert_eq!(policy.settlement(&id(1), &id(8)).unwrap().points, 0);
    let milestone = catalogue.achievement(&id(2)).unwrap().milestones.last().unwrap();
    assert!(milestone.rewards.iter().any(|reward| matches!(reward.payload, RewardPayload::Item { quantity, .. } if quantity == (i64::MAX as u64) + 1)));
}
