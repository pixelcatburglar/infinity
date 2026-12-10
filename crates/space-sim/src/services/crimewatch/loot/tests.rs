//! Pure loot-rights predicate coverage: the `HaveLootRight` branches
//! (self/NPC owner, abandoned, registered owner, non-NPC corporation,
//! matching registered fleet, freely attackable), the NPC-corporation
//! exclusion, the missing-tuple fallback, and the pickup/suspect split.

use super::*;

mod mixed_batch;

const PLAYER_OWNER: i64 = 90_000_001;

fn caller() -> LootCaller { LootCaller { character: 100, corporation: 200, fleet: Some(300) } }
fn rights() -> LootRights { LootRights { owner: 101, corporation: Some(201), fleet: Some(301), abandoned: false } }

#[test]
fn have_loot_right_branches_match_the_client_rule() {
    let c = caller();
    let r = rights();
    // Self and NPC item owners need no tuple at all.
    assert!(has_rights(&c, c.character, Some(&r), false));
    assert!(has_rights(&LootCaller { character: 7, corporation: 0, fleet: None }, 40_000, None, false));
    // Registered owner, abandoned, non-NPC corporation, current fleet match.
    assert!(has_rights(&c, PLAYER_OWNER, Some(&LootRights { abandoned: true, ..r }), false));
    assert!(has_rights(&c, PLAYER_OWNER, Some(&LootRights { owner: c.character, ..r }), false));
    assert!(has_rights(&c, PLAYER_OWNER, Some(&LootRights { owner: c.corporation, ..r }), false));
    assert!(has_rights(&c, PLAYER_OWNER, Some(&LootRights { corporation: Some(c.corporation), ..r }), false));
    assert!(has_rights(&c, PLAYER_OWNER, Some(&LootRights { fleet: c.fleet, ..r }), false));
    assert!(has_rights(&c, PLAYER_OWNER, Some(&r), true));
    assert!(!has_rights(&c, PLAYER_OWNER, Some(&r), false));
    // A fleet other than the registered one shares nothing.
    assert!(!has_rights(&LootCaller { fleet: Some(999), ..c }, PLAYER_OWNER, Some(&r), false));
}

#[test]
fn npc_corporation_member_never_shares() {
    // An NPC-corporation member's corporation carries no sharing authority,
    // so the tuple branch and the legacy fallback both refuse.
    let member = LootCaller { character: 7, corporation: 0, fleet: None };
    assert!(!has_rights(&member, PLAYER_OWNER, Some(&rights()), false));
    assert!(!has_rights(&member, PLAYER_OWNER, None, false));
    // The same owner with an NPC id range is free for them anyway.
    assert!(has_rights(&member, 40_000, None, false));
}

#[test]
fn missing_tuple_uses_only_the_corp_item_owner_fallback() {
    // No registered team: a matching player corporation takes freely; no
    // freely-attackable escape exists without the tuple.
    assert!(has_rights(&LootCaller { corporation: PLAYER_OWNER, ..caller() }, PLAYER_OWNER, None, false));
    assert!(!has_rights(&caller(), PLAYER_OWNER, None, true));
}

#[test]
fn assessment_splits_client_prevention_from_empire_flag() {
    // Authorized takes need nothing anywhere.
    assert_eq!(assessment(true, false, true, false), Assessment { required: SafetyLevel::Full, consequence: Consequence::None });
    // Unauthorized in empire: Partial required, suspect owed.
    assert_eq!(assessment(true, false, false, true), Assessment { required: SafetyLevel::Partial, consequence: Consequence::Suspect });
    // Unauthorized outside empire but non-wormhole: Partial still required,
    // no fabricated flag.
    assert_eq!(assessment(false, false, false, true), Assessment { required: SafetyLevel::Partial, consequence: Consequence::None });
    // Wormhole: no client prevention and no flag.
    assert_eq!(assessment(false, true, false, false), Assessment { required: SafetyLevel::Full, consequence: Consequence::None });
}

#[test]
fn freely_attackable_ladder_matches_client() {
    crate::tests::init_config();
    let c = caller();
    let orgs = LootOrgs::default();
    let now = 10;
    // Self, a system owner and zero-or-negative security are always free.
    assert!(freely_attackable(c.character, &c, &orgs, 0.5, None, now));
    assert!(freely_attackable(100, &c, &orgs, 0.5, None, now));
    assert!(freely_attackable(PLAYER_OWNER, &c, &orgs, 0.0, None, now));
    // A confirmed outlaw owner is free at any security.
    let outlaw = infinity_config::game().crimewatch.outlaw_threshold - 0.1;
    assert!(freely_attackable(PLAYER_OWNER, &c, &orgs, 0.9, Some(outlaw), now));
    // Safe sec refuses every organization branch, war or friendly fire.
    assert!(!freely_attackable(PLAYER_OWNER, &c, &LootOrgs { at_war: true, ..orgs }, 0.95, None, now));
    // Outside safe sec a live war frees; a corp match needs real legality.
    assert!(freely_attackable(PLAYER_OWNER, &c, &LootOrgs { at_war: true, ..orgs }, 0.5, None, now));
    assert!(freely_attackable(PLAYER_OWNER, &c,
        &LootOrgs { owner_corporation: c.corporation, friendly_fire_legal: true, at_war: false }, 0.5, None, now));
    assert!(freely_attackable(PLAYER_OWNER,
        &LootCaller { character: 7, corporation: PLAYER_OWNER, fleet: None },
        &LootOrgs { owner_corporation: PLAYER_OWNER, friendly_fire_legal: true, at_war: false }, 0.5, None, now));
    // A corporation whose legality is read false refuses honestly.
    assert!(!freely_attackable(PLAYER_OWNER, &c,
        &LootOrgs { owner_corporation: c.corporation, friendly_fire_legal: false, at_war: false }, 0.5, None, now));
}

#[test]
fn rights_tuple_encodes_client_shape() {
    let rights = LootRights { owner: 9, corporation: None, fleet: Some(11), abandoned: true };
    assert_eq!(rights_value(&rights), Value::tuple([
        Value::Int(9), Value::None, Value::Int(11), Value::Bool(true)]));
}
