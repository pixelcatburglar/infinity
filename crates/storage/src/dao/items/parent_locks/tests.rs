//! Independent invariants for persistence value types.
use super::*;

#[test]
fn captured_metadata_preserves_jump_clone_identity() {
    // An ordinary implant parked in a jump clone: the clone identity compares exactly.
    let before = Parent {
        item_id: 1, type_id: 1, owner_id: 2, location_id: 2,
        flag_id: infinity_core::consts::FLAG_IMPLANT,
        quantity: 1, singleton: true, jump_clone_id: Some(3),
        binding_owner: None,
    };
    let mut after = before.clone();
    assert!(before.same_metadata(&after));
    after.jump_clone_id = None;
    assert!(!before.same_metadata(&after));
    after.jump_clone_id = Some(4);
    assert!(!before.same_metadata(&after));
    after.jump_clone_id = before.jump_clone_id;
    assert!(before.same_metadata(&after));
}
