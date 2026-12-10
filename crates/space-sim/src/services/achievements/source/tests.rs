//! Database-free checks of historical amount, attribution and terminal projection.
//! These test normalization only; committed receipt and player-flow verification
//! lives with the gateway tests rather than a second database fixture here.
use super::*;
use crate::lua::events::combat::{CombatSlice, HpLayer};
use infinity_service::facts::{IndustryOutput, MarketFillDetails};

fn context() -> FactContext {
    FactContext { corporation_id: Some(8), alliance_id: None, faction_id: None,
        ship_id: Some(9), ship_type_id: Some(1), system_id: Some(11), station_id: None, origin: FactOrigin::Natural }
}
fn entity(character_id: Option<i64>) -> CombatEntity {
    CombatEntity { item_id: 10, type_id: 1, incarnation: [1; 16], character_id,
        corporation_id: Some(4), alliance_id: Some(5), faction_id: Some(6) }
}
fn project(event: GameEvent, sde: &Sde) -> Vec<SourceFact> {
    // Only the transfer event uses envelope time; other variants retain their
    // own terminal/slice time. Receipt identity is exercised by consumer tests.
    normalize(&EventEnvelope { event_id: "source-test".into(), kind: event.kind().into(), event,
        schema_version: crate::progress::codec::SCHEMA_VERSION, payload: String::new(), occurred_at: 99,
        recorded_at: 100, source_namespace: "business".into(), source_key: "terminal".into(), ordinal: 0,
        context: "{}".into(), causation: None, origin: "natural".into(), subject_character_id: None }, sde).unwrap()
}
fn sde() -> Sde {
    infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)
}

#[test]
fn exact_damage_aggregates_controllers_and_retains_historical_target() {
    let participant = |character, damage, final_blow| KillParticipant {
        character_id: character, entity: entity(Some(character)), final_blow,
        damage: BinaryAmount::from_f64(damage).unwrap(),
    };
    let mut participants = vec![participant(2, 0.5, false), participant(2, 0.5, false),
        participant(3, 1.0, false), participant(4, 0.75, true), participant(1, 50.0, false)];
    let mut noncharacter = participant(5, 50.0, false);
    noncharacter.entity.character_id = None;
    participants.push(noncharacter);
    assert_eq!(most_damage(&participants, 1).unwrap(), vec![2, 3]);

    let sde = infinity_sde::testing::types::combat_fixture(sde());
    let amount = BinaryAmount::from_f64(0.5).unwrap();
    let facts = project(GameEvent::DamageApplied { char_id: Some(2), context: context(),
        source: entity(Some(2)), target: entity(Some(3)), module_id: None, weapon_type_id: None,
        effect_id: None, layer: HpLayer::Shield, slices: vec![CombatSlice { index: 1, qualification_epoch: 1,
            boundary_at: 20, active_until: 20, first_occurred_at: 10, last_occurred_at: 15,
            successful_count: 1, amount: amount.clone() }] }, &sde);
    assert_eq!(facts.len(), 1);
    assert_eq!((facts[0].character, facts[0].at), (2, 10));
    assert!(matches!(&facts[0].amount, Amount::Damage(raw) if raw == &amount));
    let identity = facts[0].fact.parameters.iter().find(|p| p.key == "damaged_identity").unwrap();
    assert!(identity.values.contains(&value("character", 3)));
    assert!(!identity.values.contains(&value("character", 2)));
}

#[test]
fn industry_counts_one_job_and_market_keeps_gross_cents_and_issuer() {
    let sde = sde();
    let facts = project(GameEvent::IndustryJobCompleted { char_id: 2, delivered_by: 3, job_id: 4,
        owner_id: 5, activity_id: 1, successful_runs: 2,
        outputs: vec![IndustryOutput { type_id: 6, quantity: 20 }, IndustryOutput { type_id: 7, quantity: 30 }],
        occurred_at: 8, context: context() }, &sde);
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].character, 2);
    assert_eq!(facts[0].fact.amount, 1);
    assert_eq!(facts[0].fact.parameters[0].values.len(), 2);

    let details = MarketFillDetails { fill_id: 1, buyer_issuer_id: Some(2), seller_issuer_id: Some(3),
        buyer_owner_id: 20, seller_owner_id: 30, buyer_wallet_key: 1, seller_wallet_key: 2, regional: true,
        gross: IskAmount::from_cents(55).unwrap(), sales_tax: IskAmount::from_cents(5).unwrap(), occurred_at: 9 };
    let fill = |details| GameEvent::MarketOrderFilled { order_id: 1, buyer_id: 20, seller_id: 30,
        type_id: 4, quantity: 1, price: IskAmount::from_cents(55).unwrap(), details: Some(details) };
    let facts = project(fill(details.clone()), &sde);
    assert_eq!(facts.iter().map(|f| f.character).collect::<Vec<_>>(), vec![2, 3]);
    assert!(facts.iter().all(|f| f.at == 9 && matches!(f.amount, Amount::Isk(raw) if raw.cents() == 55)));
    let mut self_owned = details.clone();
    self_owned.seller_owner_id = self_owned.buyer_owner_id;
    assert!(project(fill(self_owned), &sde).is_empty());
    let mut self_issued = details;
    self_issued.seller_issuer_id = self_issued.buyer_issuer_id;
    assert!(project(fill(self_issued), &sde).is_empty());
}

#[test]
fn whole_site_and_duel_credit_participants_but_login_is_not_a_visit() {
    let sde = sde();
    let facts = project(GameEvent::ExplorationSiteCompleted { site_id: 1, dungeon_type: 2, archetype: Some(3),
        kind: SiteKind::Relic, participants: vec![4, 5, 4], system_id: 6, occurred_at: 7 }, &sde);
    assert_eq!(facts.len(), 4);
    for character in [4, 5] {
        assert_eq!(facts.iter().filter(|f| f.character == character && f.fact.kind == "RelicSiteCompleted").count(), 1);
        assert_eq!(facts.iter().filter(|f| f.character == character && f.fact.kind == "DataOrRelicSiteCompleted").count(), 1);
    }
    let duel = project(GameEvent::DuelAccepted { duel_id: "duel".into(), challenger_id: 4, challenged_id: 5,
        challenge_expires_at: 6, engagement_expires_at: 7, occurred_at: 8 }, &sde);
    assert_eq!(duel.iter().map(|f| (f.character, f.at)).collect::<Vec<_>>(), vec![(4, 8), (5, 8)]);
    assert!(project(GameEvent::CharacterSelected { user_id: 1, char_id: 4 }, &sde).is_empty());
    let visit = project(GameEvent::Jumped { char_id: 4, ship_id: 5, from_system_id: 6, to_system_id: 7 }, &sde);
    assert_eq!((visit[0].character, visit[0].at), (4, 99));
    assert_eq!(visit[0].fact.member, Some(value("solarsystem", 7)));
    let entry = project(GameEvent::ExplorationSiteEntered { char_id: 4, site_id: 1, dungeon_type: 2,
        archetype: Some(3), system_id: 6, occurred_at: 7 }, &sde);
    assert_eq!(entry[0].fact.member, Some(value("dungeon", 2)));
}
