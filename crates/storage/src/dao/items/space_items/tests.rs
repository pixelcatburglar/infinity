//! Typed receipt equality. A matching historical proof compares every scalar,
//! including the exact policy version string; kind and revision alone do not.
use super::TerminalReceipt;

fn receipt(version: &str, destination: Option<i64>) -> TerminalReceipt {
    TerminalReceipt {
        deployment_id: 1, item_id: 2, operation_revision: 3, format_version: 1, terminal_kind: "Scoop".into(),
        type_id: 4, source_owner_id: 5, source_location_id: 6, source_flag_id: 0, policy_namespace: "fields_deployables".into(),
        policy_version: version.into(), occurred_at: 7, actor_character_id: Some(5), destination_owner_id: destination,
        destination_location_id: destination, destination_flag_id: Some(5), expected_expires_at: None, cargo_evidence: None,
    }
}

#[test]
fn receipt_equality_covers_version_and_destination() {
    assert_eq!(receipt("beta", Some(8)), receipt("beta", Some(8)));
    assert_ne!(receipt("beta", Some(8)), receipt("1", Some(8)));
    assert_ne!(receipt("beta", Some(8)), receipt("beta", Some(9)));
}
