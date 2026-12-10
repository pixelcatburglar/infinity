//! Fractional client scores and source identity survive the marshal boundary.
use super::*;

#[test]
fn campaign_source_and_fractional_scores_preserve_signed_teams() {
    let campaign = CampaignRow { campaign_id: 1, source_item_id: 1_000_000_000_123,
        source_system_id: 42, constellation_id: 43, corporation_id: 8, defender_id: 9,
        ownership_epoch: 1, source_revision: 1, event_type: 2, starts_at: 134_000_000_000_000_000,
        adm: 3.5, defender_score: 67, state: 1, revision: 1, seed: 1,
        next_spawn_at: 134_000_000_000_000_001, next_ordinal: 4, target_nodes: 4,
        resolved_at: None, content_namespace: "sovereignty".into(), content_version: "3".into() };
    let source = campaign_source(&campaign);
    assert_eq!(marshal::loads(&marshal::dumps(&source)).unwrap(),
        Value::tuple([Value::Int(42), Value::Int(2), Value::Int(1_000_000_000_123), Value::Int(9)]));
    let scores = campaign_scores(&campaign);
    assert_eq!(marshal::loads(&marshal::dumps(&scores)).unwrap(), Value::Dict(vec![
        (Value::Int(9), Value::Float(0.67)), (Value::Int(ATTACKING_TEAM), Value::Float(0.33))]));
}
