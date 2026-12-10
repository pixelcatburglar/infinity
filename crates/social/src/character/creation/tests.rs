use super::*;
use crate::character::names::{
    name_shape_code, NAME_TOO_SHORT, NAME_TOO_LONG, NAME_CONSECUTIVE_SPACES,
    NAME_TOO_MANY_SPACES,
};
#[test]
fn name_shape_checks_configured_boundaries_and_spacing() {
    let _ = infinity_config::init_game(Default::default());
    let policy = &infinity_config::game().characters;
    assert_eq!(name_shape_code(&"a".repeat((policy.name_min_len - 1) as usize)), NAME_TOO_SHORT);
    assert_eq!(name_shape_code(&"a".repeat(policy.name_min_len as usize)), NAME_VALID);
    assert_eq!(name_shape_code(&"a".repeat((policy.name_max_len + 1) as usize)), NAME_TOO_LONG);
    assert_eq!(name_shape_code("A  B"), NAME_CONSECUTIVE_SPACES);
    assert_eq!(name_shape_code(&format!("A{}", " B".repeat((policy.name_max_spaces + 1) as usize))), NAME_TOO_MANY_SPACES);
}
