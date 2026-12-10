//! Resident law slot and scalar publication invariants that do not need a
//! database: the odd/even version protocol, the exact-token transitions a rare
//! mutation performs outside its transaction, and scope/affiliation helpers.

use super::*;


#[cfg(feature = "tests-space")]
fn owner(corporation: i64) -> OwnerKind {
    OwnerKind::Character { character: 7, corporation, alliance: None, friendly_fire: Default::default(), security: SecurityFact::new(7) }
}

#[cfg(feature = "tests-space")]
fn inputs(corporation: i64) -> LawInputs {
    LawInputs { owner: owner(corporation), wars: Vec::new() }
}

#[cfg(feature = "tests-space")]
fn scope(corporations: &[i64], characters: &[i64]) -> LawScope {
    LawScope {
        characters: characters.to_vec(),
        corporations: corporations.to_vec(),
        alliances: Vec::new(),
        war_owners: Vec::new(),
    }
}

#[cfg(feature = "tests-space")]
#[test]
fn unpublished_and_unresolved_versions_never_answer() {
    let fact = SecurityFact::new(1);
    assert!(fact.confirmed().is_none(), "version 0 is unpublished");
    assert!(fact.begin(1));
    assert!(fact.confirmed().is_none(), "an odd version is unresolved");
    assert!(fact.publish(1, 2.5));
    assert_eq!(fact.confirmed(), Some(2.5));
    assert!(fact.begin(3), "the next odd version can be reserved");
    assert!(fact.confirmed().is_none());
    assert!(!fact.publish(3, f64::NAN), "a non-finite value cannot publish");
    assert!(fact.confirmed().is_none());
    fact.seal(3);
    assert!(fact.confirmed().is_none());
    // Sealing leaves the version unresolved; the owning SecurityOwner is consumed.
    // A later reservation cannot skip the missing publication.
    assert!(!fact.begin(5));
    assert!(!fact.publish(5, 1.0), "an unreserved version cannot publish");
    assert!(fact.confirmed().is_none());
}

#[cfg(feature = "tests-space")]
#[test]
fn a_stale_reservation_cannot_replace_a_newer_publication() {
    let fact = SecurityFact::new(2);
    assert!(fact.begin(1));
    assert!(fact.publish(1, 3.0));
    assert_eq!(fact.confirmed(), Some(3.0));
    assert!(!fact.publish(1, 4.0));
    assert_eq!(fact.confirmed(), Some(3.0));
}

#[cfg(feature = "tests-space")]
#[test]
fn only_the_holding_token_transitions_a_law_slot() {
    let mut slot = LawSlot::unavailable();
    assert!(slot.bind_cold(inputs(100)));
    let bound = slot.generation();
    assert!(bound >= 1);
    assert!(!slot.bind_cold(inputs(200)), "a bound record is never replaced by a cold bind");

    assert!(!slot.restore(1, inputs(100)), "a current record is not held");
    assert!(slot.hold(1));
    assert!(matches!(&slot, LawSlot::Held { token: 1, generation } if *generation == bound));
    assert!(!slot.hold(2), "a held record does not hand over twice");
    assert!(!slot.restore(2, inputs(100)), "another token cannot restore");
    assert!(!slot.install(2, inputs(200)), "another token cannot install");
    assert!(slot.restore(1, inputs(100)));
    assert!(matches!(&slot, LawSlot::Current { generation, .. } if *generation == bound));

    assert!(slot.hold(3));
    assert!(slot.install(3, inputs(300)));
    match &slot {
        LawSlot::Current { generation, inputs } => {
            assert_eq!(*generation, bound + 1, "an installed record advances its generation");
            match &inputs.owner {
                OwnerKind::Character { corporation, .. } => assert_eq!(*corporation, 300),
                other => panic!("expected a character owner, got {other:?}"),
            }
        }
        other => panic!("expected current law, got {other:?}"),
    }
}

#[cfg(feature = "tests-space")]
#[test]
fn an_abandoned_record_stops_answering_until_a_cold_bind() {
    let mut slot = LawSlot::unavailable();
    assert!(slot.bind_cold(inputs(100)));
    assert!(slot.hold(9));
    assert!(!slot.abandon(8), "another token cannot abandon");
    assert!(slot.abandon(9));
    assert!(matches!(&slot, LawSlot::Unavailable { .. }));
    assert!(!slot.restore(9, inputs(100)), "a stale restore cannot reopen it");
    assert!(slot.bind_cold(inputs(100)), "a later cold bind may recover it");
}

#[cfg(feature = "tests-space")]
#[test]
fn scope_matches_owner_and_war_endpoints_only() {
    let mut scoped = scope(&[100], &[8]);
    scoped.alliances = vec![9];
    scoped.war_owners = vec![500];
    scoped.normalize();
    assert!(affected(&inputs(100), &scoped));
    assert!(!affected(&inputs(101), &scoped));
    scoped.characters.push(7);
    scoped.normalize();
    assert!(affected(&inputs(101), &scoped), "the character matches independently of its corporation");

    let mut warred = LawInputs {
        owner: OwnerKind::Npc { corporation: 500, component: None },
        wars: vec![WarInterval { war_id: 1, declared_by: 500, against: 501, starts_at: 0, finishes_at: None }],
    };
    assert!(affected(&warred, &scoped), "a war endpoint is in scope");
    warred.wars[0].declared_by = 502;
    warred.wars[0].against = 503;
    assert!(!affected(&warred, &scoped), "an unrelated war is not");
}

#[cfg(feature = "tests-space")]
#[test]
fn affiliation_never_invents_a_character_from_a_corporation() {
    use crate::services::crimewatch::law::ball_affiliation;
    assert_eq!(ball_affiliation(&OwnerKind::Historical { character: 7 }), (infinity_core::consts::OWNER_UNOWNED, -1));
    assert_eq!(ball_affiliation(&OwnerKind::Unowned), (infinity_core::consts::OWNER_UNOWNED, -1));
    assert_eq!(ball_affiliation(&OwnerKind::Npc { corporation: 1_000_125, component: None }), (1_000_125, -1));
    assert_eq!(ball_affiliation(&OwnerKind::Character { character: 7, corporation: 100, alliance: Some(9), friendly_fire: infinity_storage::dao::corporations::aggression::Settings { enabled: true, ..Default::default() }, security: SecurityFact::new(7) }), (100, 9));
}

#[cfg(feature = "tests-space")]
#[test]
fn commit_latch_is_set_only_by_its_marker() {
    let attempt = LawAttempt::new();
    assert!(!attempt.committed());
    assert!(!attempt.written());
    attempt.mark_written();
    assert!(attempt.written());
    assert!(!attempt.committed(), "a write is not a commit");
    attempt.mark_committed();
    assert!(attempt.committed());
}

#[cfg(feature = "tests-combat")]
impl crate::space::System {
    /// Test-only observation of one resident record's exact legal slot. True
    /// only when the record exists and its slot is precisely `Unavailable`;
    /// a missing record and a `Current` or `Held` slot all answer false.
    /// Nothing is cloned, held or mutated.
    pub(crate) fn law_is_unavailable(&self, ship: i64) -> bool {
        self.actor_combat.get(&ship)
            .is_some_and(|record| matches!(&record.law, LawSlot::Unavailable { .. }))
    }
}
