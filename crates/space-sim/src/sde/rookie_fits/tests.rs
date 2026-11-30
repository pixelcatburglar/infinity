use super::CONTENT;
use infinity_sde::rookie_fits::RookieFit;
#[test]
fn embedded_catalogue_preserves_all_four_original_fits() {
    let catalogue: Vec<RookieFit> = serde_json::from_str(CONTENT).unwrap();
    let expected = [
        (601, vec![(3638,27,1),(3651,28,1),(10039,19,1),(21857,20,1),(30839,11,1),(32465,87,1)]),
        (588, vec![(3636,27,1),(3651,28,1),(10039,19,1),(21857,20,1),(30839,11,1),(32465,87,1)]),
        (596, vec![(3634,27,1),(3651,28,1),(21857,19,1),(21853,11,1),(30839,12,1),(32465,87,1)]),
        (606, vec![(3640,27,1),(3651,28,1),(21857,19,1),(21853,11,1),(30839,12,1),(32465,87,1)]),
    ];
    for (ship, items) in expected {
        let fit = catalogue.iter().find(|fit| fit.ship == ship).unwrap();
        assert_eq!(fit.ship, ship);
        assert_eq!(fit.items, items);
    }
    assert!(!catalogue.iter().any(|fit| fit.ship == -1));
}
