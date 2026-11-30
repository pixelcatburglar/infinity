use super::*;

#[test]
fn content_limits_are_not_truncated() {
    let _ = infinity_config::init_game(Default::default());
    let cap = usize::try_from(infinity_config::game().mail.title_max_len).unwrap().min(MAX_TITLE);
    assert!(validate_content(&"x".repeat(cap), &"x".repeat(MAX_BODY)).is_ok());
    assert!(validate_content(&"x".repeat(cap + 1), "").is_err());
    assert!(validate_content("", &"x".repeat(MAX_BODY + 1)).is_err());
}
