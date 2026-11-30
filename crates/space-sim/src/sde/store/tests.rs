#[test]
fn embedded_policy_preserves_original_offers() {
    let offers = infinity_sde::store::expert_systems::parse(include_str!("../../../content/expert_system_store.json"), |_| true, |_| true).unwrap();
    assert_eq!(offers, vec![infinity_sde::store::expert_systems::ExpertOffer { type_id: 57207, quantity: 1, plex_price: 15 }, infinity_sde::store::expert_systems::ExpertOffer { type_id: 86227, quantity: 1, plex_price: 50 }]);
}
