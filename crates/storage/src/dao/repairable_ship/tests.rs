//! Independent invariants for persistence value types.
use super::*;
use infinity_core::consts::{RECOVERY_ID_FIRST, RECOVERY_ID_LAST};

#[test]
fn recovery_id_bands_separate_physical_and_business_identities() {
    for id in [RECOVERY_ID_FIRST, RECOVERY_ID_FIRST + 1, RECOVERY_ID_LAST] {
        assert!(RecoveryGroupId::new(id).is_some() && RecoveryItemId::new(id).is_some());
        assert!(ItemId::new(id).is_none());
    }
    for id in [0, -1, RECOVERY_ID_FIRST - 1, RECOVERY_ID_LAST + 1] {
        assert!(RecoveryGroupId::new(id).is_none() && RecoveryItemId::new(id).is_none());
    }
    assert!(ItemId::new(RECOVERY_ID_FIRST - 1).is_some() && ItemId::new(RECOVERY_ID_LAST + 1).is_some() && ItemId::new(0).is_none());
}
