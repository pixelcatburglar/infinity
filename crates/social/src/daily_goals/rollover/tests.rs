//! Durable rollover cursor validation.
use super::*;
#[test]
fn cursor_resets_after_downtime_and_rejects_invalid_payloads() {
    assert_eq!(cursor("{}", 20).unwrap().after_character, None);
    assert_eq!(cursor(r#"{"day_start":10,"after_character":7}"#, 20).unwrap().after_character, None);
    assert_eq!(cursor(r#"{"day_start":20,"after_character":7}"#, 20).unwrap().after_character, Some(7));
    assert!(cursor(r#"{"day_start":20,"after_character":0}"#, 20).is_err());
    assert!(cursor(r#"{"day_start":20,"after_character":null,"extra":1}"#, 20).is_err());
}
