use super::*;
use infinity_sde::{dungeons::Dungeon, missions::{Mission, JournalMessage}};
#[test]
fn reward_quote_floors_once_and_rejects_out_of_range() {
    assert_eq!((quote_isk(1.0, 123_456).ok(), quote_isk(1.1, 199_999).ok(), quote_lp(0, 450).ok(), quote_lp(3, 451).ok()), (Some(123_456), Some(219_998), Some(450), Some(586)));
    for result in [quote_isk(f64::NAN, 1), quote_isk(-1.0, 1), quote_isk(1.0, -1), quote_isk(2.0, i64::MAX), quote_lp(-1, 1), quote_lp(1, -1), quote_lp(5, i64::MAX)] {
        assert!(matches!(result, Err(CallError::Internal(_))));
    }
}

#[test]
fn kill_eligibility_uses_key_presence_and_difficulty() {
    let mut m = Mission { mission_id: 1, name_id: None, has_name: true, template: Some("agent.missionTemplatizedContent_BasicKillMission".into()), dungeon_id: Some(1), faction_id: None, cargo_type: None, cargo_qty: None, reward_type: None, reward_quantity: None, reward_lp: None, bonus_isk: 0, bonus_minutes: 0, messages: Vec::new() };
    let d = Dungeon { id: 1, name_id: None, has_name: false, difficulty: Some(2), faction_id: None, archetype: None, gated: false };
    assert!(!eligible_kill(&m, &d, 2));
    m.messages.push(JournalMessage { key: "messages.mission.briefing".into(), mission_id: 1, message_id: None });
    assert!(eligible_kill(&m, &d, 2));
    assert!(!eligible_kill(&m, &d, 1));
    m.has_name = false;
    assert!(!eligible_kill(&m, &d, 2));
}

#[test]
fn rewards_use_level_table_and_clamp_high_levels() {
    let _ = infinity_config::init_game(Default::default());
    let table = &infinity_config::game().missions.rewards;
    for level in 1..=5 {
        let reward = &table[(level - 1) as usize];
        assert_eq!(rewards(level), (reward.isk, reward.lp));
    }
    assert_eq!(rewards(i64::MAX), rewards(5));
    assert_eq!(rewards(0), rewards(5));
}
